//! Setup's step 5, "Where your uberbot lives": its rows and presses. The step's frame (title, the two-line explanation, Next) is
//! present/onboard.rs's; everything under the explanation is here: the three choices and the inline setup rows for Boat or another machine.
//!
//! The interface onboard.rs calls (keep these signatures):
//! - `rows(f, session, c)`: the rows under the explanation, in the Settings row shape (`onboard::row`, `btn`, fields named `obaon*`).
//! - `done(f)`: a choice is made (the step's mark).
//! - `next(f, session, ask)`: Next was pressed on this step; records the preselected choice when none is saved.
//! - `act(f, session, c, action, value, ask)`: a press whose action starts `ob-aon-`; Some(session patch) when it is this step's.
//! Fields named `obaon*` are kept as drafts `@f.obaon*` by onboard::act (`bfield`), so `draft(session, "@f.obaon...")` reads them.
use super::onboard::{btn, draft, row, Ask, Client, Facts};
use serde_json::{json, Value};

/// The choice made: "here", "boat" or "machine"; empty until one is.
pub const CHOICE: &str = "alwayson.choice";
/// The three options, in order: id, label, what it means.
pub const OPTIONS: &[(&str, &str, &str)] = &[
    ("here", "Stay on this computer", "Runs while this computer is on. Change anytime in Settings → Machines."),
    ("boat", "An always-on Cloud VM", "A managed cloud server that stays on. Billed by your hosting provider, not Backplane."),
    ("machine", "Another machine of yours", "Run your assistant on a home server or desktop that stays on."),
];

/// Boat's own page: what it is and its prices (checked Nov 16 2026: plans from $20 a month of server time; small $0.018 an hour, about $13 a month).
pub const BOAT_PAGE: &str = "https://boat.dev";
fn chosen<'a>(f: &'a Facts) -> &'a str { f.st.settings.get(CHOICE).map(String::as_str).unwrap_or("") }
/// The option on screen: the one pressed in this view, else the one saved, else Stay on this computer (preselected).
fn picked<'a>(f: &'a Facts, session: &'a Value) -> &'a str {
    let d = draft(session, "@ob.aon");
    if !d.is_empty() { d } else if !chosen(f).is_empty() { chosen(f) } else { "here" }
}
fn other_of(f: &Facts) -> Value { f.st.settings.get(crate::net::alwayson::other::PICKED).and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null) }
fn linked_of(f: &Facts) -> Value {
    let m = if f.machines.is_string() { serde_json::from_str::<Value>(f.machines.as_str().unwrap_or("")).unwrap_or(Value::Null) } else { f.machines.clone() };
    m["linked"].clone()
}

/// What the Cloud VM about to be made costs, as the card every client draws before the press that makes it (present/prompts.rs
/// `cloud_vm_cost_card_from_size`: the size picked in the always-on view, its hourly rate and about-monthly as typed money, who bills).
/// None when the view has no sizes to price.
pub fn cost_card_of(view: &Value) -> Option<Value> {
    let picked_size = view["sizes"]
        .as_array()
        .and_then(|zs| zs.iter().find(|z| z["picked"] == true))
        .and_then(|z| z["id"].as_str())
        .unwrap_or("small");
    let rate = view["rate"].as_f64().unwrap_or(0.0);
    let currency = view["currency"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(super::fleet::prompts::PRICE_CURRENCY);
    let region = view["region"].as_str().filter(|s| !s.is_empty());
    let billed_by = view["account"]["provider"]
        .as_str()
        .or_else(|| view["provider"].as_str())
        .filter(|s| !s.is_empty());
    super::fleet::prompts::cloud_vm_cost_card_from_size(
        picked_size,
        rate,
        currency,
        region,
        billed_by,
    )
    .or_else(|| {
        super::fleet::prompts::cloud_vm_cost_card_from_size(
            "small",
            rate,
            currency,
            region,
            billed_by,
        )
    })
    .map(|card| json!(card))
}

pub fn rows(f: &Facts, session: &Value, _c: &Client) -> Vec<Value> {
    use crate::net::alwayson::rows as ar;
    let on = picked(f, session);
    let view = ar::view_of(f.info);
    let cost_card = cost_card_of(&view);
    let mut v = vec![];
    for (id, label, note) in OPTIONS {
        // the option in effect says so in its own words, with no button: a filled Chosen beside Next was a second thing to press (one accent per screen)
        let mut r = if *id == on { row(label, &format!("Chosen\n{note}"), vec![]) } else { row(label, note, vec![btn("Choose", "ob-aon-pick", id, false)]) };
        // what it is and costs, from the provider itself: a quiet link under its row, never a second button beside Choose
        if *id == "boat" {
            r["sublink"] = json!({"label": "Pricing and details", "action": "open-url", "value": BOAT_PAGE});
            if let Some(card) = &cost_card {
                r["costCard"] = card.clone();
            }
        }
        v.push(r);
        if *id != on { continue }
        match *id {
            "boat" => {
                let mut br = ar::boat_rows(&view);
                if let Some(card) = &cost_card {
                    if let Some(make_row) = br.iter_mut().find(|x| x["label"] == "Make it") {
                        make_row["costCard"] = card.clone();
                    }
                }
                v.extend(br);
            }
            "machine" => v.extend(ar::other_rows(&other_of(f), &linked_of(f), &|k| format!("obaon{k}"), &|k| draft(session, &format!("@f.obaon{k}")).to_string())),
            _ => {}
        }
        // the sign-in panel of the machine whose Sign in there was pressed, under its row
        if *id != "here" { v.extend(super::signin_there::open_rows(f.info)) }
    }
    v
}

/// Short human label for where the assistant runs (for Step 3's compact summary row).
pub fn summary_place(f: &Facts, session: &Value) -> &'static str {
    match picked(f, session) {
        "boat" => "Cloud VM",
        "machine" => "Another machine",
        _ => "This computer",
    }
}

/// Done once a choice is saved. Stay on this computer is preselected (D2) and Next saves it, so the step is one press; but a step the person
/// has not reached is not marked done (a new install showed it ticked and counted in "1 of 5 done" before it was ever seen).
pub fn done(f: &Facts) -> bool { !chosen(f).is_empty() }

/// Next: Stay on this computer is recorded at once; a Boat once it is made (make.rs records `boat`), another machine once one is picked
/// (other.rs records `machine`). Until then Next leaves the step not done, so setup comes back to it.
pub fn next(f: &Facts, session: &Value, ask: &mut Ask) {
    if chosen(f).is_empty() && picked(f, session) == "here" { ask.put(CHOICE, "here"); }
}

pub fn act(_f: &Facts, session: &Value, _c: &Client, action: &str, value: &str, ask: &mut Ask) -> Option<Value> {
    match action {
        "ob-aon-pick" if OPTIONS.iter().any(|o| o.0 == value) => { if value == "here" { ask.put(CHOICE, "here"); } Some(json!({"drafts": {"@ob.aon": value}})) }
        // the Boat's and the other machine's presses: to the hub as Settings, Machines sends them
        a if a.starts_with("alwayson-") => {
            let fields = json!({"addr": draft(session, "@f.obaonaddr"), "code": draft(session, "@f.obaoncode")});
            ask.send("alwayson.act", json!({"action": a, "value": value, "fields": fields}));
            Some(if a == "alwayson-other-pair" { json!({"drafts": {"@f.obaonaddr": "", "@f.obaoncode": ""}}) } else { json!({}) })
        }
        // Sign it in to your agents (lane G's panel: `machine-signin*`) and Move your uberbot there (`alwayson-move`: net/alwayson makes the uberbot first when there is none, then the home move)
        a if a.starts_with("machine-signin") => {
            let fields: serde_json::Map<String, Value> = super::signin_there::FIELDS.iter().map(|k| (k.to_string(), json!(draft(session, &format!("@f.{k}"))))).collect();
            ask.send("machines.page.act", json!({"action": a, "value": value, "fields": fields}));
            Some(json!({}))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_boat_and_machine_presses_go_to_the_hub() {
        let st = crate::state::State::default(); let info = json!({}); let f = Facts::of(&st, &info);
        let c = Client { phone: false, os: "linux".into(), launcher: false };
        let session = json!({"drafts": {"@f.obaonaddr": "http://nas:3797", "@f.obaoncode": "ABCD"}});
        let mut ask = Ask { hub: "h", rid: 0, cmds: vec![] };
        assert!(act(&f, &session, &c, "alwayson-other-pair", "", &mut ask).is_some());
        let cmd = ask.cmds.last().unwrap().to_string();
        assert!(cmd.contains("alwayson.act") && cmd.contains("http://nas:3797") && cmd.contains("ABCD"), "{cmd}");
        assert!(act(&f, &session, &c, "machine-signin-open", "p1", &mut ask).is_some()); assert!(ask.cmds.last().unwrap().to_string().contains("machines.page.act"));
        assert!(act(&f, &session, &c, "alwayson-move", "p1", &mut ask).is_some()); assert!(ask.cmds.last().unwrap().to_string().contains("alwayson.act"), "the move makes the uberbot first when there is none");
        assert!(act(&f, &session, &c, "kicad-path", "", &mut ask).is_none());
        let r = rows(&f, &json!({"drafts": {"@ob.aon": "boat"}}), &c);
        assert!(r.iter().any(|x| x["label"] == "Connect a hosting account"), "{r:?}");
        let r = rows(&f, &json!({"drafts": {"@ob.aon": "machine"}}), &c);
        assert!(r.iter().any(|x| x["label"] == "Install Backplane there"));
        assert!(!done(&f), "nothing saved: not done yet (Stay on this computer is preselected, and Next saves it)");
        let r = rows(&f, &json!({}), &c); assert!(r.iter().any(|x| x["label"] == "An always-on Cloud VM" && x["sublink"]["value"] == BOAT_PAGE && x["sublink"]["label"] == "Pricing and details" && x["note"].as_str().unwrap().contains("not Backplane")), "what it is, who bills, and a link to the provider");
        assert!(!r.iter().filter(|x| x["buttons"][0]["action"] == "ob-aon-pick" || x["note"].as_str().is_some_and(|n| n.starts_with("Chosen"))).any(|x| format!("{}{}{}", x["label"], x["note"], x["sublink"]["label"]).to_lowercase().contains("boat")), "the three choices say Cloud VM");
        let r = rows(&f, &json!({}), &c); assert!(r[0]["buttons"].as_array().unwrap().is_empty() && r[0]["note"].as_str().unwrap().starts_with("Chosen\n"), "the option in effect says Chosen, with no button: {}", r[0]);
        assert!(r.iter().skip(1).filter(|x| x["buttons"][0]["action"] == "ob-aon-pick").all(|x| x["buttons"][0]["label"] == "Choose" && x["buttons"][0]["on"] == false), "the others are quiet Choose buttons");
    }

    #[test]
    fn cloud_vm_onboarding_attaches_typed_cost_card_before_creation() {
        let st = crate::state::State::default();
        let alwayson = json!({
            "sizes": [
                {"id": "small", "picked": false, "fits": true, "line": "Small: 2 vCPU"},
                {"id": "default", "picked": true, "fits": true, "line": "Medium: 4 vCPU"}
            ],
            "rate": 0.036,
            "region": "eu-west",
            "account": {"email": "person@example.com", "can_start": true}
        });
        let info = json!({"alwayson": alwayson.to_string()});
        let f = Facts::of(&st, &info);
        let c = Client { phone: false, os: "linux".into(), launcher: false };
        let r = rows(&f, &json!({"drafts": {"@ob.aon": "boat"}}), &c);

        let choice = r.iter().find(|x| x["label"] == "An always-on Cloud VM").unwrap();
        assert_eq!(choice["costCard"]["plan_id"], "default");
        assert_eq!(choice["costCard"]["plan_name"], "Medium");
        assert_eq!(choice["costCard"]["label_key"], "onboard.cloud.cost.summary");
        assert_eq!(choice["costCard"]["requires_confirm"], true);
        let make = r.iter().find(|x| x["label"] == "Make it").unwrap();
        assert_eq!(make["costCard"]["plan_id"], "default");
        let args = make["costCard"]["args"].as_array().unwrap();
        assert!(args.iter().any(|a| a["k"] == "region" && a["v"] == "eu-west"));
        assert!(!args.iter().any(|a| a["k"] == "billed_by"), "no hub English prose in billed_by when provider name is absent");
        let serialized = make["costCard"].to_string();
        assert!(!serialized.contains('$'), "costCard must never pre-format currency symbols");
        assert!(!serialized.to_ascii_lowercase().contains("boat"));

        // When region is absent, never invent one (e.g. no fake "us-east").
        let empty_info = json!({});
        let f_empty = Facts::of(&st, &empty_info);
        let r_empty = rows(&f_empty, &json!({}), &c);
        let choice_empty = r_empty.iter().find(|x| x["label"] == "An always-on Cloud VM").unwrap();
        let empty_args = choice_empty["costCard"]["args"].as_array().unwrap();
        assert!(!empty_args.iter().any(|a| a["k"] == "region"), "unknown region must be omitted, never invented");
    }
}
