//! A bot's presence as every client draws it (docs/PHONE-DATA.md, Presence): one bot, one object, whichever hub the client is on. Where it
//! lives (`home`), where it can work (`worksOn`), what is kept ready to become its home (`standby`), its one status line and what may be pressed.
//!
//! The hub sends keys and fields, never a sentence: `label_key` names a line in the clients' own catalogs (`i18n/*.msg`, `presence.*`) and
//! `args` are its values, so each client says it in its own language. `reason_code` says why in a word a client can act on, `revision` names
//! this exact state: a press carries it (`presence.act`), and a press on a state that is gone gets the fresh one back instead of acting.
//! Made from what the hub already keeps (net/home.rs `Facts`, the linked machines); the rules (`presence_of`) are pure and tested.
//! The older `home` object (net/home.rs) stays as it is for clients from before this; its `kind` value `boat` is a wire word only.
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;

/// One of the person's linked machines, as presence needs it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Machine {
    /// its link id here, its mesh id (`mid`, "" until known) and its name
    pub link: String, pub mid: String, pub name: String,
    /// an always-on Cloud VM of the person's; `org`: one their organization runs (a Cloud Hub)
    pub cloud: bool, pub org: bool,
    /// since when its link has not answered (unix ms); None while it answers
    pub away_since: Option<u64>,
    /// what this hub holds for it
    pub queued: usize,
}

/// What presence is made of, read from the hub (`read`).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Facts {
    /// the home's facts (net/home.rs)
    pub home: super::home::Facts,
    /// the bot: its id and name ("" when this hub has no uberbot yet: no presence)
    pub bid: String, pub bot: String,
    /// the person's paired machines other than this one
    pub machines: Vec<Machine>,
    /// this machine was set to stay on (Settings, Machines: an always-on machine of the person's own)
    pub stays_on: bool,
    /// the link of the machine the person picked as their own always-on one (`alwayson.other`), "" for none
    pub picked: String,
    /// the home said it is restarting (an update, a planned restart) before its link went quiet: it is not away, it is coming back
    pub restarting: bool,
}

/// The move's phases a client has a line for; any other is said without one.
const PHASES: &[&str] = &["checking", "copying", "files", "log", "switching", "back", "undoing", "retrying"];
/// Phases that can also carry live `done` / `total` counts (`presence.moving.<phase>.progress`).
const PROGRESS_PHASES: &[&str] = &["files", "log"];

fn arg(k: &str, v: Value) -> Value { json!({"k": k, "v": v}) }
/// A time of day: `v` is unix ms, the client writes it as its own clock does.
fn arg_time(k: &str, ms: u64) -> Value { json!({"k": k, "v": ms, "as": "time"}) }

/// What kind of machine holds the home: `cloud` (the person's always-on Cloud VM), `org` (a Cloud Hub their organization runs),
/// `selfhosted` (a machine of theirs set to stay on) or `desktop` (a computer that is on when it is on).
fn home_kind(f: &Facts, link: &str) -> &'static str {
    if link.is_empty() { return if f.stays_on { "selfhosted" } else { "desktop" } }
    let m = f.machines.iter().find(|m| m.link == link);
    if m.is_some_and(|m| m.org) { "org" }
    else if m.is_some_and(|m| m.cloud) || (!f.home.boat_link.is_empty() && link == f.home.boat_link) { "cloud" }
    else if !f.picked.is_empty() && link == f.picked { "selfhosted" }
    else { "desktop" }
}

/// The presence object from its facts; null when there is no bot to speak of.
pub fn presence_of(f: &Facts) -> Value {
    if f.bid.is_empty() { return Value::Null }
    let h = super::home::home_of(&f.home);
    let link = f.home.at["link"].as_str().unwrap_or("");
    let here = link.is_empty();
    let (home_name, online) = (h["name"].as_str().unwrap_or("").to_string(), h["online"] == true);
    let mut home = json!({"mid": h["id"], "name": home_name, "kind": home_kind(f, link), "here": here, "online": online});
    if let Some(t) = h.get("awaySince") { home["awaySince"] = t.clone() }
    let queued = h["queuedCount"].as_u64().unwrap_or(0);
    let mv = &h["moving"];
    // one state, one line: a move is said before an absence (the move is why), a failure before either
    let (state, reason, key, tone, mut args): (&str, &str, String, &str, Vec<Value>) = match mv["state"].as_str() {
        Some("failed") => {
            let to = mv["to"].as_str().unwrap_or("");
            // why, as the move itself says it (net/homemove.rs writes `reason_code` and its catalog spelling `label_key` beside the words): the
            // client has a line for each that says what to do about it. A record without one (an older hub's, or the sending side's job) is said plainly.
            let rec = &f.home.moving;
            let code = rec["reason_code"].as_str().filter(|c| !c.is_empty()).unwrap_or("move.failed");
            let key = match rec["label_key"].as_str().filter(|k| !k.is_empty() && !to.is_empty() && !k.contains('_')) { Some(k) => k.to_string(), None => if to.is_empty() { "presence.move.failed.out".into() } else { "presence.move.failed".into() } };
            // the line for a missing sign-in names the agent; without its name it is said plainly, never with a hole
            let provider = rec["provider"].as_str().unwrap_or("");
            let key = if key == "presence.move.failed.provider.missing" && provider.is_empty() { "presence.move.failed".to_string() } else { key };
            let mut a = if to.is_empty() { vec![] } else { vec![arg("to", json!(to))] };
            if key == "presence.move.failed.provider.missing" { a.push(arg("provider", json!(provider))) }
            ("move_failed", code, key, "bad", a)
        }
        Some("moving") => {
            let raw_phase = mv["step"].as_str().unwrap_or("");
            let phase = match raw_phase {
                "devices" | "vault" | "accounts" => "copying",
                other => other,
            };
            let to = mv["to"].as_str().unwrap_or("");
            let done = mv["done"].as_u64();
            let total = mv["total"].as_u64().filter(|&t| t > 0);
            let known = PHASES.contains(&phase);
            let mut a = if to.is_empty() { vec![] } else { vec![arg("to", json!(to))] };
            let key = match (to.is_empty(), done, total) {
                (true, Some(d), Some(t)) => {
                    a.push(arg("done", json!(d)));
                    a.push(arg("total", json!(t)));
                    a.push(arg("pct", json!((d.min(t) * 100) / t)));
                    "presence.moving.out.progress".to_string()
                }
                (true, _, _) => "presence.moving.out".to_string(),
                (false, Some(d), Some(t)) if PROGRESS_PHASES.contains(&phase) => {
                    a.push(arg("done", json!(d)));
                    a.push(arg("total", json!(t)));
                    a.push(arg("pct", json!((d.min(t) * 100) / t)));
                    format!("presence.moving.{phase}.progress")
                }
                (false, _, _) if known => format!("presence.moving.{phase}"),
                (false, _, _) => "presence.moving".into(),
            };
            let tone = if phase == "retrying" { "warn" } else { "" };
            ("moving", if known { phase } else { "moving" }, key, tone, a)
        }
        // it said it is restarting (its link is quiet meanwhile, and is not counted away): nothing is wrong and it is coming back
        _ if !here && f.restarting => ("updating", "home.restarting", "presence.restarting".into(), "", vec![]),
        _ if !online => {
            let since = h["awaySince"].as_u64().filter(|&t| t > 0);
            // a computer that does not answer is most likely asleep or off; a cloud machine that does not answer is a fault to look at, and is not called sleep
            let cloud = matches!(home_kind(f, link), "cloud" | "org");
            let key = format!("presence.{}{}{}", if cloud { "unreachable" } else { "asleep" }, if since.is_some() { ".since" } else { "" }, if queued > 0 { ".queued" } else { "" });
            let mut a = vec![];
            if let Some(t) = since { a.push(arg_time("time", t)) }
            if queued > 0 { a.push(arg("n", json!(queued))) }
            (if cloud { "unreachable" } else { "asleep" }, "home.away", key, "", a)
        }
        _ => ("awake", "", if here { "presence.awake.here" } else { "presence.awake" }.into(), "", vec![]),
    };
    args.insert(0, arg("home", json!(home_name))); args.insert(0, arg("bot", json!(f.bot)));
    // where it can work: every machine of the person's that is not its home, this one first when the home is elsewhere
    let mut works = vec![];
    if !here { works.push(json!({"mid": f.home.me_id, "name": f.home.me_name, "here": true, "online": true, "queued": 0})) }
    for m in f.machines.iter().filter(|m| m.link != link) {
        let mut w = json!({"mid": m.mid, "link": m.link, "name": m.name, "here": false, "online": m.away_since.is_none(), "queued": m.queued});
        if let Some(t) = m.away_since.filter(|&t| t > 0) { w["awaySince"] = json!(t) }
        works.push(w);
    }
    let mut acts = vec![];
    if h["canMoveHere"] == true { acts.push(json!({"id": "move_here", "label_key": "presence.act.move.here", "requires_interactive": true})) }
    if state == "move_failed" { acts.push(json!({"id": "dismiss", "label_key": "presence.act.dismiss", "requires_interactive": false})) }
    let mut o = json!({
        "bid": f.bid, "name": f.bot, "home": home, "state": state, "reason_code": reason,
        "label_key": key, "args": args, "tone": tone,
        // the sidebar says the line only while there is something to know: the bot is not simply awake at its home
        "attention": state != "awake",
        // a restart is said quietly: nothing is wrong and nothing is to be done
        "quiet": state == "updating",
        "worksOn": works, "standby": [], "queued": queued, "allowed_actions": acts,
    });
    if !mv.is_null() {
        let mut m = json!({"to": mv["to"], "phase": mv["step"].as_str().unwrap_or(""), "state": mv["state"]});
        if let (Some(done), Some(total)) = (mv["done"].as_u64(), mv["total"].as_u64().filter(|&t| t > 0)) {
            m["done"] = json!(done);
            m["total"] = json!(total);
        }
        o["move"] = m;
    }
    o["revision"] = json!(revision(&o));
    o
}

/// The name of one exact state: the same facts give the same name on every hub and after a restart (FNV-1a of the object as written).
/// Streams directly into the FNV-1a accumulator without allocating a temporary JSON String.
fn revision(o: &Value) -> String {
    struct Fnv(u64);
    impl std::io::Write for Fnv {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            for &b in buf {
                self.0 ^= b as u64;
                self.0 = self.0.wrapping_mul(0x100000001b3);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut h = Fnv(0xcbf29ce484222325);
    let _ = serde_json::to_writer(&mut h, o);
    format!("{:016x}", h.0)
}

/// What a press asks for, checked against the state it was pressed on: `Err(fresh)` when that state is gone (the client draws `fresh` and a quiet
/// line, `presence.stale`), `Ok(id)` when the action is still offered. An action that was never offered is refused in words.
pub fn pressed<'a>(now: &'a Value, id: &str, revision: &str) -> Result<Result<&'a str, Value>, String> {
    let offered = now["allowed_actions"].as_array().into_iter().flatten().find_map(|a| a["id"].as_str().filter(|x| *x == id));
    if now["revision"].as_str() != Some(revision) { return Ok(Err(json!({"stale": true, "label_key": "presence.stale", "presence": now}))) }
    offered.map(Ok).ok_or_else(|| "that is not offered now".to_string())
}

/// The facts as this hub has them now.
pub async fn read(hub: &Arc<Hub>) -> Facts {
    let home = super::home::read(hub).await;
    let uber = crate::bots::api::uber_named(hub).await;
    let info = hub.info_arc();
    let pd = super::start::peering().map(|p| p.page_data());
    read_with(hub, home, uber, info.as_ref(), pd.as_ref()).await
}
pub(crate) async fn read_with(hub: &Arc<Hub>, home: super::home::Facts, (bid, bot): (String, String), info: &Value, page_data: Option<&Value>) -> Facts {
    let picked_raw = hub.setting_lean(super::alwayson::other::PICKED).await.unwrap_or_default();
    let stays_on = hub.setting_lean(super::alwayson::other::STAYS_ON).await.as_deref() == Some("on");
    read_with_settings(hub, home, (bid, bot), info, page_data, stays_on, &picked_raw)
}
/// Cached extraction of `enterprise["bridge"]["peerListen"]` so `info["enterprise"]` is not re-parsed on every view update.
fn enterprise_peer_listen(info: &Value) -> String {
    let Some(raw) = info["enterprise"].as_str() else { return String::new() };
    if raw.is_empty() { return String::new() }
    static CACHE: std::sync::LazyLock<std::sync::Mutex<(String, String)>> = std::sync::LazyLock::new(Default::default);
    let mut g = CACHE.lock().unwrap();
    if g.0 == raw {
        return g.1.clone();
    }
    let listen = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|ent| ent["bridge"]["peerListen"].as_str().map(str::to_string))
        .unwrap_or_default();
    g.0.clear();
    g.0.push_str(raw);
    g.1 = listen.clone();
    listen
}
pub(crate) fn read_with_settings(hub: &Arc<Hub>, home: super::home::Facts, (bid, bot): (String, String), info: &Value, page_data: Option<&Value>, stays_on: bool, picked_raw: &str) -> Facts {
    let mut machines = vec![];
    if let Some(d) = page_data {
        let listen = enterprise_peer_listen(info);
        let held = super::farsend::global().map(|o| o.items()).unwrap_or_default();
        let bots = crate::bots::api::of(hub);
        let aon: Value = info["alwayson"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
        let ent: Value = info["enterprise"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
        for l in d["linked"].as_array().into_iter().flatten().filter(|l| l["state"] == "paired") {
            let link = l["id"].as_str().unwrap_or("").to_string();
            let org = !listen.is_empty() && super::machines::hostport(l["url"].as_str().unwrap_or("")) == super::machines::hostport(&listen);
            machines.push(Machine {
                mid: bots.as_ref().and_then(|b| b.mid_known(&link)).unwrap_or_default(), name: l["name"].as_str().unwrap_or("").to_string(),
                cloud: super::machinespage::is_cloud_parsed(l, &aon, &ent) && !org, org, away_since: hub.mirrors().away_since(&link),
                queued: held.iter().filter(|h| h.link == link).count(), link,
            });
        }
    }
    let picked: Value = if picked_raw.is_empty() { Value::Null } else { serde_json::from_str(picked_raw).unwrap_or(Value::Null) };
    // the home's own word that it is restarting, over the peer socket (net/peerws.rs `peer_draining`), until its grace runs out
    let restarting = { let l = home.at["link"].as_str().unwrap_or(""); !l.is_empty() && super::peerws::is_draining(&hub.cfg.home, l) };
    Facts { home, bid, bot, machines, restarting, stays_on,
        picked: picked["link"].as_str().unwrap_or("").to_string() }
}
/// The presence object now (`hello.presence`, `k:"presence"`, `shown.presence`); null when this hub has no uberbot.
pub async fn now(hub: &Arc<Hub>) -> Value { presence_of(&read(hub).await) }
pub(crate) async fn now_with(hub: &Arc<Hub>, home: super::home::Facts, uber: (String, String), info: &Value, page_data: Option<&Value>) -> Value {
    presence_of(&read_with(hub, home, uber, info, page_data).await)
}
pub(crate) fn now_with_settings(hub: &Arc<Hub>, home: super::home::Facts, uber: (String, String), info: &Value, page_data: Option<&Value>, stays_on: bool, picked_raw: &str) -> Value {
    presence_of(&read_with_settings(hub, home, uber, info, page_data, stays_on, picked_raw))
}

/// `presence.act {id, revision}`: a press on the presence line or the bot's page. A press on a state that has changed does nothing and
/// answers `{stale: true, label_key, presence}`; else it does what the action is and answers `{presence}`.
pub struct PresenceRpc;
impl RpcHandler for PresenceRpc {
    fn methods(&self) -> &'static [&'static str] { &["presence.get", "presence.act"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let reply = |v: Value| vec![json!({"t":"reply","id":id,"ok":true,"result":v})];
            let fail = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            let cur = now(hub).await;
            if m == "presence.get" { return reply(json!({"presence": cur})) }
            match pressed(&cur, p["id"].as_str().unwrap_or(""), p["revision"].as_str().unwrap_or("")) {
                Err(e) => fail(&e),
                Ok(Err(stale)) => reply(stale),
                Ok(Ok("move_here")) => match super::homemove::start(hub, "back").await { Ok(_) => reply(json!({"presence": now(hub).await})), Err(e) => fail(&e) },
                Ok(Ok(_)) => { super::homemove::dismiss(hub).await; reply(json!({"presence": now(hub).await})) }
            }
        })
    }
}
pub fn install(hub: &Arc<Hub>) { hub.register_rpc(Arc::new(PresenceRpc)); }

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::home::Facts as Home;
    fn m(link: &str, name: &str) -> Machine { Machine { link: link.into(), mid: format!("m-{link}"), name: name.into(), ..Default::default() } }
    fn here() -> Facts { Facts { home: Home { me_id: "m-me".into(), me_name: "Desktop".into(), ..Default::default() }, bid: "b1".into(), bot: "Bub".into(), ..Default::default() } }
    fn at(link: &str, name: &str) -> Facts { let mut f = here(); f.home.at = json!({"link": link, "name": name}); f.home.home_id = format!("m-{link}"); f }
    fn args(p: &Value) -> Vec<(String, Value)> { p["args"].as_array().unwrap().iter().map(|a| (a["k"].as_str().unwrap().to_string(), a["v"].clone())).collect() }

    #[test] fn no_bot_no_presence() { assert!(presence_of(&Facts::default()).is_null()); }

    #[test] fn one_machine_the_bot_is_awake_at_home_and_nothing_asks_for_attention() {
        let p = presence_of(&here());
        assert_eq!((p["state"].as_str(), p["label_key"].as_str(), p["attention"].as_bool()), (Some("awake"), Some("presence.awake.here"), Some(false)));
        assert_eq!(p["home"], json!({"mid":"m-me","name":"Desktop","kind":"desktop","here":true,"online":true}));
        assert_eq!((p["worksOn"].clone(), p["standby"].clone(), p["allowed_actions"].clone()), (json!([]), json!([]), json!([])), "alone: nowhere else to work, nothing to press");
        let mut f = here(); f.stays_on = true; assert_eq!(presence_of(&f)["home"]["kind"], "selfhosted", "a machine set to stay on");
    }

    #[test] fn two_and_three_machines_one_bot_with_a_home_and_the_rest_to_work_on() {
        let mut f = at("L1", "Cloud VM"); f.home.boat_link = "L1".into();
        f.machines = vec![Machine { cloud: true, ..m("L1", "Cloud VM") }];
        let p = presence_of(&f);
        assert_eq!((p["home"]["kind"].as_str(), p["home"]["here"].as_bool(), p["label_key"].as_str()), (Some("cloud"), Some(false), Some("presence.awake")));
        assert_eq!(p["worksOn"], json!([{"mid":"m-me","name":"Desktop","here":true,"online":true,"queued":0}]), "this machine is where it works; the home is not listed twice");
        f.machines.push(Machine { away_since: Some(1_700_000_000_000), queued: 2, ..m("L2", "Laptop") });
        let p = presence_of(&f);
        assert_eq!(p["worksOn"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Desktop", "Laptop"]);
        assert_eq!(p["worksOn"][1], json!({"mid":"m-L2","link":"L2","name":"Laptop","here":false,"online":false,"queued":2,"awaySince":1_700_000_000_000u64}));
        assert_eq!(p["state"], "awake", "a machine it works on being off does not put the bot to sleep");
        assert_eq!(p["allowed_actions"][0], json!({"id":"move_here","label_key":"presence.act.move.here","requires_interactive":true}));
    }

    #[test] fn the_kind_tells_a_cloud_vm_from_an_organizations_cloud_hub_and_from_a_machine_of_ones_own() {
        let mut f = at("L1", "acme-hub"); f.machines = vec![Machine { org: true, ..m("L1", "acme-hub") }];
        assert_eq!(presence_of(&f)["home"]["kind"], "org");
        let mut f = at("L1", "nas"); f.machines = vec![m("L1", "nas")]; f.picked = "L1".into();
        assert_eq!(presence_of(&f)["home"]["kind"], "selfhosted");
        f.picked.clear(); assert_eq!(presence_of(&f)["home"]["kind"], "desktop");
    }

    #[test] fn a_home_that_is_off_is_asleep_with_since_and_what_waits_as_fields() {
        let mut f = at("L1", "Desktop"); f.home.me_name = "Laptop".into(); f.home.away_since = Some(1_700_000_000_000); f.home.queued = 2;
        let p = presence_of(&f);
        assert_eq!((p["state"].as_str(), p["reason_code"].as_str(), p["label_key"].as_str(), p["attention"].as_bool()), (Some("asleep"), Some("home.away"), Some("presence.asleep.since.queued"), Some(true)));
        assert_eq!(p["args"], json!([{"k":"bot","v":"Bub"},{"k":"home","v":"Desktop"},{"k":"time","v":1_700_000_000_000u64,"as":"time"},{"k":"n","v":2}]), "values, never a sentence: the client writes the clock time");
        assert_eq!(p["allowed_actions"], json!([]), "no takeover while the home is away (docs/remote-architecture.md 9.7)");
        f.home.queued = 0; assert_eq!(presence_of(&f)["label_key"], "presence.asleep.since");
        f.home.away_since = Some(0); assert_eq!(presence_of(&f)["label_key"], "presence.asleep");
        f.home.queued = 1; assert_eq!(presence_of(&f)["label_key"], "presence.asleep.queued");
    }

    #[test] fn a_move_says_its_phase_by_key_and_a_failed_one_can_be_dismissed() {
        let mut f = at("L1", "Desktop"); f.home.moving = json!({"to":"Mac mini","state":"moving","step":"copying"});
        let p = presence_of(&f);
        assert_eq!((p["state"].as_str(), p["reason_code"].as_str(), p["label_key"].as_str()), (Some("moving"), Some("copying"), Some("presence.moving.copying")));
        assert_eq!(p["move"], json!({"to":"Mac mini","phase":"copying","state":"moving"}));
        assert_eq!(p["allowed_actions"], json!([]), "nothing else is offered while it moves");
        f.home.moving["step"] = json!("mystery"); assert_eq!(presence_of(&f)["label_key"], "presence.moving", "a phase without a line of its own is said plainly");
        f.home.moving = json!({"to":"Mac mini","state":"moving","step":"files","done":120,"total":600});
        let p = presence_of(&f);
        assert_eq!(p["label_key"], "presence.moving.files.progress");
        assert_eq!(p["move"], json!({"to":"Mac mini","phase":"files","state":"moving","done":120,"total":600}));
        assert!(args(&p).contains(&("pct".to_string(), json!(20))));
        f.home.moving = json!({"to":"Mac mini","state":"moving","step":"log","done":500,"total":1000});
        assert_eq!(presence_of(&f)["label_key"], "presence.moving.log.progress");
        f.home.moving = json!({"to":"Mac mini","state":"moving","step":"vault"});
        assert_eq!(presence_of(&f)["label_key"], "presence.moving.copying");
        f.home.moving = json!({"to":"Mac mini","state":"failed","why":"disk full there"});
        let p = presence_of(&f);
        assert_eq!((p["state"].as_str(), p["reason_code"].as_str(), p["label_key"].as_str(), p["tone"].as_str()), (Some("move_failed"), Some("move.failed"), Some("presence.move.failed"), Some("bad")), "words it has no code for: said plainly");
        assert_eq!(args(&p), [("bot".to_string(), json!("Bub")), ("home".to_string(), json!("Desktop")), ("to".to_string(), json!("Mac mini"))], "the machine's own English never rides in a value");
        f.home.moving = json!({"to":"Mac mini","state":"failed","why":"Mac mini has 120 MB of disk free","reason_code":"presence.move.failed.disk_full","label_key":"presence.move.failed.disk.full"});
        assert_eq!((presence_of(&f)["reason_code"].clone(), presence_of(&f)["label_key"].clone()), (json!("presence.move.failed.disk_full"), json!("presence.move.failed.disk.full")), "the move's own code, and the key in catalog spelling");
        f.home.moving = json!({"to":"Mac mini","state":"failed","reason_code":"presence.move.failed.provider_missing","label_key":"presence.move.failed.provider.missing","provider":"Claude Code"});
        assert_eq!((presence_of(&f)["label_key"].clone(), args(&presence_of(&f)).last().cloned()), (json!("presence.move.failed.provider.missing"), Some(("provider".to_string(), json!("Claude Code")))), "the agent to sign in is named");
        f.home.moving["provider"] = json!(""); assert_eq!(presence_of(&f)["label_key"], "presence.move.failed", "without its name: plainly, never a line with a hole");
        f.home.moving = json!({"to":"Mac mini","state":"failed","reason_code":"presence.move.failed.disk_full","label_key":"presence.move.failed.disk.full"});
        f.home.moving["label_key"] = json!("presence.move.failed.disk_full");
        assert_eq!(presence_of(&f)["label_key"], "presence.move.failed", "a key that is not in catalog spelling is never handed on");
        assert!(p["allowed_actions"].as_array().unwrap().iter().any(|a| a["id"] == "dismiss"));
        // the machine sending it away knows no name for where it goes: lines without one
        let mut f = here(); f.home.moving = json!({"state":"moving","step":"copying","note":"94000 events"});
        assert_eq!((presence_of(&f)["label_key"].clone(), presence_of(&f)["args"].clone()), (json!("presence.moving.out"), json!([{"k":"bot","v":"Bub"},{"k":"home","v":"Desktop"}])));
        f.home.moving = json!({"state":"failed","note":"disk full there"}); assert_eq!(presence_of(&f)["label_key"], "presence.move.failed.out");
    }

    #[test] fn a_cloud_machine_that_does_not_answer_is_unreachable_not_asleep_and_a_restart_is_said_quietly() {
        let mut f = at("L1", "cloud-vm"); f.home.boat_link = "L1".into(); f.home.away_since = Some(1_700_000_000_000); f.home.queued = 1;
        let p = presence_of(&f);
        assert_eq!((p["state"].as_str(), p["label_key"].as_str(), p["attention"].as_bool()), (Some("unreachable"), Some("presence.unreachable.since.queued"), Some(true)));
        f.restarting = true;
        let p = presence_of(&f);
        assert_eq!((p["state"].as_str(), p["reason_code"].as_str(), p["label_key"].as_str(), p["tone"].as_str(), p["quiet"].as_bool()), (Some("updating"), Some("home.restarting"), Some("presence.restarting"), Some(""), Some(true)));
        assert_eq!(p["allowed_actions"], json!([]));
        f.home.away_since = None; assert_eq!(presence_of(&f)["state"], "updating", "its link is quiet but not counted away while it restarts");
        f.restarting = false; assert_eq!(presence_of(&f)["state"], "awake", "a restart it came back from is over");
    }

    #[test] fn every_key_the_hub_can_send_is_in_all_three_catalogs() {
        let mut keys: Vec<String> = ["presence.awake", "presence.awake.here", "presence.asleep", "presence.asleep.since", "presence.asleep.queued", "presence.asleep.since.queued",
            "presence.unreachable", "presence.unreachable.since", "presence.unreachable.queued", "presence.unreachable.since.queued", "presence.restarting",
            "presence.moving", "presence.moving.out", "presence.moving.out.progress", "presence.move.failed", "presence.move.failed.out", "presence.stale", "presence.act.move.here", "presence.act.dismiss",
            "presence.kind.cloud", "presence.kind.org", "presence.kind.selfhosted", "presence.kind.desktop", "presence.home.here", "presence.home.kind"].map(String::from).to_vec();
        keys.extend(PHASES.iter().map(|p| format!("presence.moving.{p}")));
        keys.extend(PROGRESS_PHASES.iter().map(|p| format!("presence.moving.{p}.progress")));
        keys.extend(super::super::homemove::botmove::ALL_PREFLIGHT_REASON_CODES.iter().map(|c| super::super::homemove::botmove::catalog_key(c)));
        for lang in ["en", "es", "ja"] {
            let text = std::fs::read_to_string(format!("{}/../../i18n/{lang}.msg", env!("CARGO_MANIFEST_DIR"))).unwrap();
            for k in &keys { assert!(text.lines().any(|l| l.starts_with(&format!("{k} = "))), "{lang}.msg has no {k}"); }
        }
    }

    /// The legacy brand is a wire word and an identifier only: no message any client can draw (the catalogs all four clients say their words
    /// from, in every language) carries it. Keys may; what a person reads may not.
    #[test] fn no_catalog_message_says_the_legacy_brand() {
        for lang in ["en", "es", "ja"] {
            let text = std::fs::read_to_string(format!("{}/../../i18n/{lang}.msg", env!("CARGO_MANIFEST_DIR"))).unwrap();
            for l in text.lines().filter(|l| !l.starts_with('#')) {
                let Some((k, v)) = l.split_once(" = ") else { continue };
                let low = v.to_lowercase();
                assert!(!low.split(|c: char| !c.is_alphanumeric()).any(|w| w == "boat" || w == "boats"), "{lang}.msg {k} says the legacy brand: {v}");
            }
        }
        // and the kinds a client can be sent never include the wire word
        for f in [here(), at("L1", "x")] { assert!(["cloud", "org", "selfhosted", "desktop"].contains(&presence_of(&f)["home"]["kind"].as_str().unwrap())); }
        let mut f = at("L1", "cloud-vm"); f.home.boat_link = "L1".into();
        assert_eq!((super::super::home::home_of(&f.home)["kind"].clone(), presence_of(&f)["home"]["kind"].clone()), (json!("boat"), json!("cloud")), "the old object keeps its wire word for old clients; presence says cloud");
    }

    /// Every code a client can be handed has words in en, es and ja under its catalog spelling: the lists their owners export, all in one place.
    #[test] fn every_exported_code_has_words_in_all_three_catalogs() {
        use crate::bots::action as act;
        let mut codes: Vec<String> = act::ALL_REASON_CODES.iter().map(|c| c.to_string()).collect();
        codes.extend([act::ActionState::Reserved, act::ActionState::Running, act::ActionState::Succeeded, act::ActionState::Failed, act::ActionState::Cancelled, act::ActionState::OutcomeUnknown].map(|s| s.label_key().to_string()));
        codes.extend(super::super::homemove::botmove::ALL_PREFLIGHT_REASON_CODES.iter().map(|c| c.to_string()));
        codes.extend(crate::present::fleet::ALL_FLEET_LABEL_KEYS.iter().map(|c| c.to_string()));
        for list in [crate::present::fleet::delivery::ALL_DELIVERY_LABEL_KEYS, crate::present::fleet::prompts::ALL_PROMPT_LABEL_KEYS, crate::present::bot_tasks::ALL_BOT_TASK_LABEL_KEYS,
            crate::present::bot_tasks::ALL_APPROVAL_CARD_LABEL_KEYS, crate::present::fleet::mem_conflict::ALL_MEM_CONFLICT_LABEL_KEYS] { codes.extend(list.iter().map(|c| c.to_string())); }
        for lang in ["en", "es", "ja"] {
            let text = std::fs::read_to_string(format!("{}/../../i18n/{lang}.msg", env!("CARGO_MANIFEST_DIR"))).unwrap();
            for c in &codes { let k = super::super::homemove::botmove::catalog_key(c); assert!(!k.contains('_') && text.lines().any(|l| l.starts_with(&format!("{k} = "))), "{lang}.msg has no {k} (code {c})"); }
        }
    }

    #[test] fn a_press_on_a_state_that_is_gone_gets_the_fresh_one_and_does_nothing() {
        let mut f = at("L1", "Desktop");
        let before = presence_of(&f);
        assert_eq!(pressed(&before, "move_here", before["revision"].as_str().unwrap()), Ok(Ok("move_here")));
        f.home.away_since = Some(5);
        let after = presence_of(&f);
        assert_ne!(before["revision"], after["revision"], "another state, another name");
        let r = pressed(&after, "move_here", before["revision"].as_str().unwrap()).unwrap().unwrap_err();
        assert_eq!((r["stale"].as_bool(), r["label_key"].as_str(), r["presence"]["state"].as_str()), (Some(true), Some("presence.stale"), Some("asleep")));
        assert!(pressed(&after, "move_here", after["revision"].as_str().unwrap()).is_err(), "not offered while the home is away");
        assert_eq!(presence_of(&f)["revision"], after["revision"], "the same facts, the same name");
    }

    #[test] fn streaming_fnv_revision_matches_to_string_fnv() {
        let legacy = |o: &Value| -> String {
            let mut h: u64 = 0xcbf29ce484222325;
            for b in o.to_string().bytes() { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); }
            format!("{h:016x}")
        };
        for f in [here(), at("L1", "Desktop")] {
            let mut o = presence_of(&f);
            o.as_object_mut().unwrap().remove("revision");
            assert_eq!(revision(&o), legacy(&o), "streaming FNV-1a must match to_string() FNV-1a byte-for-byte");
        }
    }
}
