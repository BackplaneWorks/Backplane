//! Settings, Machines: the rows every client draws (the desktop through the presenter, the phones through `machines.page`) and
//! what a press does (`machines.page.act`). Rows are `{label, note, buttons:[{label, action, value, on}], fields?:[{name, hint,
//! secret, value}], tone?}`, voice.page's shape. Linked machines, requests to answer, machines found (suggestions: never trusted),
//! pair a machine (address + code), make a code. The data is `Peering::page_data`; the rows are a pure function of it.
use super::{peering::Peering, sign};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "buttons": buttons}) }
/// How long a code or a request still works, in words: whole minutes, "under a minute" at the end (a count of seconds read as a stopwatch).
pub fn left_words(secs: u64) -> String { if secs < 60 { "under a minute left".into() } else { format!("{} min left", (secs + 30) / 60) } }
fn field(name: &str, hint: &str, value: &str) -> Value { json!({"name": name, "hint": hint, "secret": false, "value": value}) }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }

/// The rows. `draft`: the text typed in a field so far ("" for a client that keeps its own).
pub fn rows(d: &Value, draft: &dyn Fn(&str) -> String) -> Vec<Value> {
    let mut r = vec![];
    let linked = d["linked"].as_array().cloned().unwrap_or_default();
    if linked.is_empty() { r.push(row("Linked machines", "None yet. Make a code here and enter it on the other machine, or enter its code below.", vec![])) }
    for l in &linked {
        let shown = if super::peering::over_link(s(l, "url")) { "reached over its own link" } else { s(l, "url") };
        let (mut note, mut b) = match s(l, "state") {
            // one of the owner's machines: its agents can be signed in from here (present/signin_there.rs)
            "paired" => (format!("{} · Paired", shown), vec![crate::present::signin_there::open_button(s(l, "id"))]),
            "no" => (format!("{} · Not yours", shown), vec![btn("Mine", "machine-mine", s(l, "id"), false)]),
            _ => (format!("{} · Unpaired: nobody approved this link. Confirm it is yours, or pair again with a code.", shown), vec![btn("Mine", "machine-mine", s(l, "id"), false)]),
        };
        let vlabel = s(l, "versionLabel");
        if !vlabel.is_empty() {
            note.push_str(" · ");
            note.push_str(vlabel);
        }
        let older = l["older"].as_bool().unwrap_or(false);
        if older {
            note.push_str(" · older version — update for newer features");
        }
        b.push(btn("Remove", "machine-remove", s(l, "id"), false));
        let mut x = row(s(l, "name"), &note, b);
        if s(l, "state") == "unpaired" || older { x["tone"] = json!("warn") }
        r.push(x);
    }
    // machines the linked ones are linked to: one press asks for a code through them, the person approves on that machine
    for v in d["via"].as_array().into_iter().flatten() {
        if linked.iter().any(|l| super::machines::hostport(s(l, "url")) == super::machines::hostport(s(v, "url"))) { continue }
        r.push(row(if s(v, "name").is_empty() { s(v, "url") } else { s(v, "name") }, &format!("{} · linked to {}, not to this machine yet. Pairing asks you to approve on that machine.", s(v, "url"), s(v, "via_name")),
            vec![btn("Pair", "machine-introduce", &format!("{}\u{1f}{}", s(v, "via"), s(v, "url")), true)]));
    }
    if !linked.is_empty() {
        let mut x = row("Rename a machine", "How this machine calls another: one word or a few, never the same as another's. Agents and the composer (~name) use it.", vec![btn("Rename", "machine-rename", "", true)]);
        x["fields"] = json!([field("rfrom", "Machine now called", &draft("rfrom")), field("rname", "New name", &draft("rname"))]);
        r.push(x);
    }
    for q in d["requests"].as_array().into_iter().flatten() {
        r.push(row(&format!("{} wants to pair", s(q, "name")), &format!("{} · check code {} (it must match the one on that machine) · {}", s(q, "url"), s(q, "check"), left_words(q["left"].as_u64().unwrap_or(0))),
            vec![btn("Approve", "machine-approve", s(q, "id"), true), btn("Deny", "machine-deny", s(q, "id"), false)]));
    }
    for f in d["found"].as_array().into_iter().flatten() {
        let mut x = row(s(f, "name"), &format!("{} · found on the network{}", s(f, "url"), if f["same_user"] == false { ", another account's" } else { "" }), vec![btn("Pair", "machine-pair", s(f, "url"), true)]);
        x["fields"] = json!([field("fcode", "Code from that machine", &draft("fcode"))]);
        r.push(x);
    }
    let mut p = row("Pair a machine", "Enter the other machine's address and the code it made. It then asks you there to approve.", vec![btn("Pair", "machine-pair", "", true)]);
    p["fields"] = json!([field("maddr", "Address (https://box.example.ts.net or http://box:3787)", &draft("maddr")), crate::present::settings::field_w("mcode", "Code", &draft("mcode"), 10)]);
    r.push(p);
    // attempts made from here: under the form, so the form does not move when one appears
    for o in d["outgoing"].as_array().into_iter().flatten() {
        let st = s(o, "status");
        // a pairing that never started says only its reason; one the other machine refused says so
        let failed = st.strip_prefix("failed: ");
        let note = if st == "waiting" { format!("Approve it on that machine. Check code {}.", s(o, "check")) } else { failed.unwrap_or(st).to_string() };
        let label = if s(o, "address").is_empty() { "Pairing".to_string() } else { format!("Pairing with {}", s(o, "address")) };
        let mut x = row(&label, &note, vec![]);
        if st.starts_with("refused") || failed.is_some() { x["tone"] = json!("bad") }
        r.push(x);
    }
    let c = &d["code"];
    r.push(if c.is_object() {
        {
            let addrs: Vec<&str> = c["addresses"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let at = if addrs.is_empty() { s(c, "address").to_string() } else { addrs.join(" or ") };
            row("Machine code", &format!("{} · enter it with {} on the other machine · works once, {}. You approve its request here.", s(c, "code"), at, left_words(c["left"].as_u64().unwrap_or(0))), vec![btn("Make another", "machine-code", "", false)])
        }
    } else { row("Make a code", "A code lets one machine ask to pair with this one. Nothing links until you approve its request here.", vec![btn("Make a code", "machine-code", "", false)]) });
    r
}

/// What a press does. `fields`: {maddr, mcode, fcode} as typed. Ok is the reply's extra (usually `{}`), Err the reason to show.
pub async fn act(p: &Arc<Peering>, hub: &Arc<Hub>, action: &str, value: &str, fields: &Value) -> Result<Value, String> {
    let f = |k: &str| fields[k].as_str().unwrap_or("").trim().to_string();
    match action {
        "machine-code" => p.make_code().await,
        a if a.starts_with("machine-signin") => crate::settings::accounts_there::act(hub, a, value, fields).await,
        // a masked box's Send on the sign-in panel: the typed text is in `fields` of this request only
        "secret-save" if crate::settings::accounts_there::is_save(value) => crate::settings::accounts_there::save(hub, value, fields).await,
        // the always-on rows on the phones' Machines page (their fields are addr and code)
        a if a.starts_with("alwayson-") => super::alwayson::act(hub, &super::alwayson::shared(), a, value, fields).await,
        a if a.starts_with("enterprise-") => {
            let sh = super::enterprise_hub::shared();
            let r = super::enterprise_hub::act(hub, &sh, a, value, fields).await;
            sh.publish(hub).await;
            r
        }
        "machine-home" => super::homemove::start(hub, value).await,
        "machine-approve" => p.approve(hub, value).await.map(|_| json!({})),
        "machine-deny" => p.deny(hub, value).await.map(|_| json!({})),
        "machine-remove" | "machine-mine" => {
            if !p.table.with(|t| t.peer(value).map_or(false, |r| !r.revoked)) { return Err("no such link".into()) }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let ev = if action == "machine-remove" { json!({"$":"PeerSet","id":value,"name":"","url":"","revoked":true,"at":now}) } else { json!({"$":"SettingSet","key":format!("peer.own.{value}"),"value":"owner","at":now}) };
            let name = p.table.with(|t| t.peer(value).map(|r| r.name.clone()).unwrap_or_default());
            hub.commit(&ev).await.map_err(|e| format!("{e:#}"))?;
            // removed: its threads, bots and asks leave this machine's views now, and its mirror goes from the disk
            if action == "machine-remove" { p.unpeered(value); super::farsync::forget_link(hub, value, &name).await; }
            Ok(json!({}))
        }
        "machine-introduce" => {
            let (via, url) = value.split_once('\u{1f}').ok_or("which machine?")?;
            p.introduce(hub, via, url).await.map(|(id, check)| json!({"attempt": id, "check": check})).inspect_err(|e| p.pair_failed(url, e))
        }
        "machine-rename" => {
            let (from, to) = (f("rfrom"), f("rname"));
            let rows: Vec<(String, String)> = p.table.with(|t| t.live().into_iter().map(|x| (x.id, x.name)).collect());
            let Some(id) = rows.iter().find(|(i, n)| *i == from || crate::bots::mesh::word(n) == crate::bots::mesh::word(&from)).map(|r| r.0.clone()) else { return Err(format!("no linked machine is called {from}")) };
            let to = crate::net::botnet::clean(&to);
            crate::bots::mesh::name_free(&rows, &id, &to, &crate::net::botnet::name().await)?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            hub.commit(&json!({"$":"PeerSet","id":id,"name":to,"url":"","revoked":false,"at":now})).await.map_err(|e| format!("{e:#}"))?;
            Ok(json!({}))
        }
        "machine-pair" => {
            let (addr, code) = if value.is_empty() { (f("maddr"), f("mcode")) } else { (value.to_string(), f("fcode")) };
            if addr.starts_with("bp1:") || code.starts_with("bp1:") {
                let inv = if addr.starts_with("bp1:") { addr } else { code };
                let Some(i) = sign::invite_parse(&inv) else { p.pair_failed("", "not an invite"); return Err("not an invite".into()) };
                return p.join(hub, &i, "").await.map(|(_, n)| json!({"linked": n})).inspect_err(|e| p.pair_failed(&i.url, e));
            }
            // (the reason is also the reply's error; the page keeps it as a row because Settings shows no reply)
            p.pair_with(hub, &addr, &code).await.map(|(id, check)| json!({"attempt": id, "check": check})).inspect_err(|e| p.pair_failed(&addr, e))
        }
        _ => Err("unknown action".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_says_the_minutes_it_has_left() {
        let rs = rows(&json!({"code": {"code": "ABCD", "address": "http://h:3787", "left": 600}}), &|_| String::new());
        assert!(rs.iter().any(|r| r["note"].as_str().unwrap_or("").contains("works once, 10 min left.")), "{rs:?}");
        assert_eq!((left_words(59), left_words(60), left_words(89), left_words(90)), ("under a minute left".into(), "1 min left".into(), "1 min left".into(), "2 min left".into()));
    }
    #[test]
    fn the_pairing_code_box_is_short_and_the_address_box_is_not() {
        let rs = rows(&json!({}), &|_| String::new());
        let p = rs.iter().find(|r| r["label"] == "Pair a machine").unwrap();
        assert_eq!((p["fields"][0]["name"].as_str(), p["fields"][0].get("w")), (Some("maddr"), None));
        assert_eq!((p["fields"][1]["name"].as_str(), p["fields"][1]["w"].as_u64()), (Some("mcode"), Some(10)));
    }
    #[test]
    fn linked_machine_rows_show_version_and_warn_when_older() {
        let d = json!({
            "linked": [
                {"id": "p1", "name": "desktop", "url": "http://d:3797", "state": "paired", "versionLabel": "v0.16.0 (d0ac5f6)"},
                {"id": "p2", "name": "laptop", "url": "http://l:3797", "state": "paired", "versionLabel": "v0.15.2 (abc1234)", "older": true}
            ]
        });
        let rs = rows(&d, &|_| String::new());
        let desk = rs.iter().find(|r| r["label"] == "desktop").unwrap();
        assert!(desk["note"].as_str().unwrap().contains("v0.16.0 (d0ac5f6)"));
        assert!(desk.get("tone").is_none());
        let lap = rs.iter().find(|r| r["label"] == "laptop").unwrap();
        assert!(lap["note"].as_str().unwrap().contains("v0.15.2 (abc1234)"));
        assert!(lap["note"].as_str().unwrap().contains("older version — update for newer features"));
        assert_eq!(lap["tone"], "warn");
    }
}
