//! Explicitly delegated browser Machines access. The socket authenticates the
//! browser device. Every mutation must still match a button on the current page.
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn destination<'a>(
    a: &str,
    v: &'a str,
    panel: &'a str,
    home: &'a str,
    sub: bool,
) -> Option<&'a str> {
    let first = v.split('\u{1f}').next().unwrap_or("");
    match a {
        "machine-home" if v == "back" && !home.is_empty() => Some(home),
        "machine-pair"
        | "machine-home"
        | "machine-home-replace"
        | "machine-home-reclaim"
        | "machine-home-reclaim-ask"
        | "machine-home-reclaim-cancel"
        | "machine-home-reclaim-dismiss"
        | "machine-home-dismiss"
        | "machine-home-preflight"
        | "settings-page"
        | "machine-enterprise-sync"
        | "enterprise-vm-connect"
        | "enterprise-vm-disconnect"
        | "alwayson-move"
        | "alwayson-move-replace"
        | "machine-approve"
        | "machine-deny"
        | "machine-signin-open"
        | "machine-signin-close"
        | "machine-steps-hide"
        | "machine-steps-check"
        | "machine-terminal-open" => Some(v),
        "fleet-update-start" => Some(if v.is_empty() { "@fleet" } else { v }),
        "fleet-update-cancel" => Some("@fleet"),
        "machine-code" => Some("@here"),
        "machine-signin"
        | "machine-signin-install"
        | "machine-signin-stop"
        | "machine-signin-term"
        | "machine-signin-key"
        | "machine-signin-keymode"
            if first == panel && !panel.is_empty() =>
        {
            Some(panel)
        }
        "machine-signin-sync" | "machine-signin-sync-cancel" if sub && !panel.is_empty() => {
            Some(panel)
        }
        "secret-save"
            if sub
                && !panel.is_empty()
                && (v == "@signin-sync"
                    || (crate::settings::accounts_there::is_save(v)
                        && v.split('\u{1f}').nth(1) == Some(panel))) =>
        {
            Some(panel)
        }
        "copy" | "open-url" if sub && !panel.is_empty() => Some(panel),
        _ => None,
    }
}

fn project(rows: Vec<Value>, panel: &str, home: &str) -> Vec<Value> {
    rows.into_iter()
        .filter_map(|mut row| {
            let sub = row["sub"] == true;
            let bind = |buttons: &mut Vec<Value>| buttons.retain_mut(|b| {
                let Some(dest) = destination(s(b, "action"), s(b, "value"), panel, home, sub)
                else {
                    return false;
                };
                b["destination"] = json!(dest);
                true
            });
            for c in row.get_mut("readiness").and_then(|r| r.get_mut("checks")).and_then(Value::as_array_mut).into_iter().flatten() {
                if let Some(b) = c["buttons"].as_array_mut() { bind(b); }
            }
            let buttons = row["buttons"].as_array_mut()?;
            bind(buttons);
            if buttons.is_empty()
                && !sub
                && !row["step"].is_string()
                && !row["phase"].is_string()
                && !row["progress"].is_number()
                && row["intro"] != true
                && !row["machine"].is_string()
            {
                return None;
            }
            Some(row)
        })
        .collect()
}

fn validate(rows: &[Value], p: &Value) -> Result<(), String> {
    let (a, v, d) = (s(p, "action"), s(p, "value"), s(p, "destination"));
    if matches!(a, "copy" | "open-url" | "machine-terminal-open" | "machine-signin-term") {
        return Err("This button opens in the browser".into());
    }
    let found = rows
        .iter()
        .flat_map(|r| std::iter::once(r).chain(r["readiness"]["checks"].as_array().into_iter().flatten()))
        .flat_map(|r| r["buttons"].as_array().into_iter().flatten())
        .any(|b| {
            if s(b, "action") != a || s(b, "value") != v {
                return false;
            }
            if a == "machine-pair" {
                let addr = if v.is_empty() {
                    s(&p["fields"], "maddr").trim()
                } else {
                    v
                };
                let code = s(&p["fields"], if v.is_empty() { "mcode" } else { "fcode" }).trim();
                return d == addr
                    && !addr.starts_with("bp1:")
                    && !code.starts_with("bp1:")
                    && super::pairflow::normalize(addr).is_some();
            }
            !d.is_empty() && s(b, "destination") == d
        });
    if found {
        Ok(())
    } else {
        Err("This action or its destination changed. Refresh Machines and try again.".into())
    }
}

pub async fn request(
    hub: &Arc<Hub>,
    method: &str,
    p: &Value,
    allowed: impl Fn() -> bool,
) -> Result<Value, String> {
    let peer = super::start::peering()
        .filter(|peer| peer.home == hub.cfg.home)
        .ok_or("Machines are unavailable")?;
    if method == "machines.setup.page" { super::enterprise_hub::refresh_soon(hub); }
    crate::settings::accounts_there::summarize_soon(hub, false);
    let rows = super::machinespage::page_now(hub, &peer).await;
    let info = hub.info_now();
    let panel = crate::present::signin_there::of(&info);
    let home: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default())
        .unwrap_or(Value::Null);
    let rows = project(rows, s(&panel, "link"), s(&home, "link"));
    if method == "machines.setup.page" {
        let busy = crate::present::signin_there::busy(&info)
            || rows
                .iter()
                .any(|r| matches!(s(r, "phase"), "connecting" | "waiting" | "moving" | "retrying"));
        return Ok(json!({"rows":rows,"busy":busy}));
    }
    validate(&rows, p)?;
    if !allowed() {
        return Err("Machines access was removed".into());
    }
    super::machinespage::act(&peer, hub, s(p, "action"), s(p, "value"), &p["fields"]).await?;
    Ok(json!({"destination":p["destination"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readiness_fixes_and_cloud_retries_are_bound_to_the_offered_target() {
        let rows = project(vec![
            json!({"step":"todo","buttons":[],"readiness":{"checks":[{"label":"Install","done":false,
                "buttons":[{"action":"machine-signin-open","value":"link-a"}]}]}}),
            json!({"vmId":"vm-a","phase":"failed","buttons":[{"action":"enterprise-vm-connect","value":"vm-a"},
                {"action":"enterprise-vm-stop","value":"vm-a"}]}),
        ], "", "");
        assert_eq!(rows[1]["buttons"].as_array().unwrap().len(),1);
        for b in [&rows[0]["readiness"]["checks"][0]["buttons"][0], &rows[1]["buttons"][0]] {
            assert!(validate(&rows,b).is_ok());
            let mut wrong = b.clone(); wrong["destination"] = json!("other");
            assert!(validate(&rows,&wrong).is_err());
        }
    }
    #[test]
    fn owner_actions_require_current_button_and_matching_destination() {
        let rows = project(
            vec![json!({"sub":true,"buttons":[
                {"action":"machine-signin","value":"a\u{1f}codex"},
                {"action":"machine-signin","value":"b\u{1f}codex"},
                {"action":"machine-remove","value":"a"},
                {"action":"machine-steps-hide","value":"a"},
                {"action":"machine-home","value":"back"},
                {"action":"machine-home-replace","value":"a"},
                {"action":"alwayson-move-replace","value":"a"},
                {"action":"machine-pair","value":""}
            ]})],
            "a",
            "b",
        );
        let request = |a: &str, v: &str, d: &str| json!({"action":a,"value":v,"destination":d});
        assert!(validate(&rows, &request("machine-signin", "a\u{1f}codex", "a")).is_ok());
        assert!(validate(&rows, &request("machine-signin", "a\u{1f}codex", "b")).is_err());
        assert!(validate(&rows, &request("machine-signin", "b\u{1f}codex", "b")).is_err());
        assert!(validate(&rows, &request("machine-remove", "a", "a")).is_err());
        assert!(validate(&rows, &request("machine-home", "back", "b")).is_ok());
        assert!(validate(&rows, &request("machine-home", "back", "a")).is_err());
        assert!(validate(&rows, &request("machine-home-replace", "a", "a")).is_ok());
        assert!(validate(&rows, &request("machine-home-replace", "a", "b")).is_err());
        assert!(validate(&rows, &request("alwayson-move-replace", "a", "a")).is_ok());
        assert!(validate(&rows, &request("alwayson-move-replace", "a", "b")).is_err());
        assert!(validate(&rows, &request("machine-steps-hide", "a", "a")).is_ok());
        assert!(validate(&rows, &request("machine-steps-hide", "a", "b")).is_err());
        assert!(validate(&rows, &request("machine-steps-hide", "b", "b")).is_err());
        let mut pair = request("machine-pair", "", "http://box:4000");
        pair["fields"] = json!({"maddr":"http://box:4000","mcode":"CODE"});
        assert!(validate(&rows, &pair).is_ok());
        pair["fields"]["mcode"] = json!("bp1:different-destination");
        assert!(validate(&rows, &pair).is_err());
    }
}
