//! Setup's step 2, "Backplane Cloud": an account is offered, never required. Signing in (or making the account: the sign-in page does
//! both) links this computer by itself (net/enterprise_autolink.rs), lets the phone connect without Tailscale and makes an always-on
//! Cloud VM possible; Stay local leaves everything on this computer. Next takes Stay local, so the step is one press either way.
//!
//! The interface onboard.rs calls:
//! - `step(f, session)`: the step as drawn.
//! - `next(f, ask)`: Next was pressed on this step; records Stay local when nothing is chosen.
//! - `act(f, session, action, value, ask)`: a press whose action starts `ob-cloud-`; Some(session patch) when it is this step's.
//! - `open_url(info)`: the sign-in page of a sign-in in flight, which the desktop opens once after its Continue press.
//! The server address box is `obcloudurl`, kept as the draft `@f.obcloudurl` by onboard::act (`bfield`).
use super::onboard::{btn, draft, row, Ask, Facts, Step};
use serde_json::{json, Value};

/// "local" once the person chose to stay local; empty until then. Signing in needs no mark: the sign-in is the choice.
pub const CHOICE: &str = "onboard.cloud";
pub const TITLE: &str = "Backplane Cloud";
pub const BODY: &str = "Optional. Backplane works fully on this computer with no account. An account links this computer, connects your phone without Tailscale, and can keep your uberbot running on an always-on Cloud VM.";
const FIELD: &str = "obcloudurl";

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn parsed(info: &Value, k: &str) -> Value { serde_json::from_str(s(info, k)).unwrap_or(Value::Null) }
/// The account as the hub's two Enterprise views have it: (signed in, email, organization, the link's state).
fn account(info: &Value) -> (bool, String, String, String) {
    let (st, hub) = (parsed(info, "enterprise.status"), parsed(info, "enterprise"));
    let pick = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };
    (st["connected"] == true || hub["signedIn"] == true, pick(s(&st, "email"), s(&hub, "email")), pick(s(&st, "org_name"), s(&hub, "tenantName")),
        if hub["autolink"].is_object() { pick(s(&hub["autolink"], "state"), "idle") } else { String::new() })
}
fn local(f: &Facts) -> bool { f.st.settings.get(CHOICE).map(String::as_str) == Some("local") }

/// The sign-in page of a sign-in in flight; empty when none is.
pub fn open_url(info: &Value) -> String { s(&parsed(info, "enterprise")["login"], "url").to_string() }

/// Done once signed in, or once Stay local is chosen.
pub fn done(f: &Facts) -> bool { account(f.info).0 || local(f) }

/// What this computer's own link says, in the step's words; None where there is nothing to say (the server does not link desktops).
fn link_note(state: &str) -> Option<&'static str> {
    Some(match state {
        "connected" => "Linked to your account. Your other devices reach it without Tailscale.",
        "linking" | "idle" | "reconnecting" => "Linking to your account.",
        "unlinked" | "unlinked_by_admin" => "Not linked. Link it in Settings, Accounts.",
        "" | "disabled_on_server" => return None,
        _ => "Not linked yet. Settings, Accounts says why.",
    })
}

pub fn step(f: &Facts, session: &Value) -> Step {
    let (signed, email, org, link) = account(f.info);
    let hub = parsed(f.info, "enterprise");
    let mut rows = vec![];
    if signed {
        let who = match (email.is_empty(), org.is_empty()) {
            (false, false) => format!("Signed in as {email} ({org})."),
            (false, true) => format!("Signed in as {email}."),
            _ => "Signed in.".to_string(),
        };
        rows.push(row("Your account", &who, vec![btn("Manage", "ob-open-accounts", "", false)]));
        if let Some(n) = link_note(&link) { rows.push(row("This computer", n, vec![])); }
        rows.push(row("Your phone", "Sign in with the same account in the Backplane app on your phone. It connects without Tailscale.", vec![]));
        rows.push(row("Always-on Cloud VM", "Optional. It keeps your uberbot running while this computer is off. Choose it in Where your uberbot lives, later in setup.", vec![]));
    } else {
        let pending = open_url(f.info);
        if !pending.is_empty() {
            rows.push(row("Finish signing in", "Sign in or make your account on the page in your browser. This page carries on by itself.",
                vec![btn("Open the sign-in page", "open-url", &pending, false), btn("Cancel", "ob-cloud-cancel", "", false)]));
        } else {
            let url = if session["drafts"][format!("@f.{FIELD}")].is_string() { draft(session, &format!("@f.{FIELD}")).to_string() } else { s(&hub, "url").to_string() };
            let url = if url.trim().is_empty() { crate::enterprise::DEFAULT_URL.to_string() } else { url };
            let mut r = row("Sign in or create an account", "One sign-in does both: new here, it makes your account. This computer then links itself. Running your own server? Put its address in the box.",
                vec![btn("Continue with GitHub", "ob-cloud-signin", "github", true), btn("Continue with Google", "ob-cloud-signin", "google", false)]);
            r["fields"] = json!([{"name": FIELD, "hint": "Server address", "secret": false, "value": url}]);
            r["sublink"] = json!({"label": "Use single sign-on or an API token", "action": "ob-open-accounts", "value": ""});
            rows.push(r);
        }
        if let Some(e) = hub["err"].as_str().filter(|e| !e.is_empty()) { let mut r = row("The sign-in did not finish", e, vec![]); r["tone"] = json!("warn"); rows.push(r); }
        const LOCAL: &str = "No account. Everything stays on this computer and nothing is sent to Backplane Cloud. You can sign in later in Settings, Accounts.";
        rows.push(if local(f) { row("Stay local", &format!("Chosen\n{LOCAL}"), vec![]) } else { row("Stay local", LOCAL, vec![btn("Skip, stay local", "ob-cloud-local", "", false)]) });
    }
    Step { id: "cloud", group: "", title: TITLE.into(), body: BODY.into(), rows, choices: vec![], panel: String::new(), done: done(f), task: true, accept: true }
}

/// Next with nothing chosen is Stay local: the account is offered, never required.
pub fn next(f: &Facts, ask: &mut Ask) { if !done(f) { ask.put(CHOICE, "local"); } }

/// This step's presses. `ob-cloud-local` is finished by onboard::act (it goes on to the next step), so it is not here.
pub fn act(_f: &Facts, session: &Value, action: &str, value: &str, ask: &mut Ask) -> Option<Value> {
    match action {
        "ob-cloud-signin" if matches!(value, "github" | "google") => {
            ask.send("enterprise.act", json!({"action": "enterprise-login", "value": value, "fields": {"ent_url": draft(session, &format!("@f.{FIELD}")).trim(), "ent_org": ""}}));
            Some(json!({}))
        }
        "ob-cloud-cancel" => { ask.send("enterprise.act", json!({"action": "enterprise-login-cancel", "value": "", "fields": {}})); Some(json!({})) }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn info(status: Value, hub: Value) -> Value { json!({"enterprise.status": status.to_string(), "enterprise": hub.to_string()}) }
    fn labels(x: &Step) -> Vec<String> { x.rows.iter().map(|r| s(r, "label").to_string()).collect() }
    fn acts(x: &Step) -> Vec<String> { x.rows.iter().flat_map(|r| r["buttons"].as_array().cloned().unwrap_or_default()).map(|b| format!("{}:{}", s(&b, "action"), s(&b, "value"))).collect() }

    #[test] fn signed_out_offers_an_account_a_server_address_and_staying_local() {
        let st = crate::state::State::default(); let i = info(json!({"connected": false}), json!({"signedIn": false})); let f = Facts::of(&st, &i);
        let x = step(&f, &json!({}));
        assert_eq!(labels(&x), ["Sign in or create an account", "Stay local"]);
        assert_eq!(acts(&x), ["ob-cloud-signin:github", "ob-cloud-signin:google", "ob-cloud-local:"]);
        assert_eq!(x.rows[0]["fields"][0]["name"], FIELD); assert_eq!(x.rows[0]["fields"][0]["value"], crate::enterprise::DEFAULT_URL, "the server address is there to change");
        assert!(!x.done && x.task && x.accept, "nothing chosen: not done, and Next takes Stay local");
        // a self-hoster's address, as typed, goes with the sign-in; nothing else does
        let session = json!({"drafts": {"@f.obcloudurl": " https://cloud.example.com "}});
        assert_eq!(step(&f, &session).rows[0]["fields"][0]["value"], " https://cloud.example.com ");
        let mut ask = Ask { hub: "h", rid: 1, cmds: vec![] };
        assert!(act(&f, &session, "ob-cloud-signin", "google", &mut ask).is_some());
        let cmd = ask.cmds.last().unwrap().to_string();
        assert!(cmd.contains("enterprise.act") && cmd.contains("enterprise-login") && cmd.contains("https://cloud.example.com") && cmd.contains("google"), "{cmd}");
        assert!(act(&f, &session, "ob-cloud-signin", "evil", &mut ask).is_none() && act(&f, &session, "ob-kicad", "", &mut ask).is_none());
        // Next with nothing chosen records Stay local, and nothing is sent anywhere else
        let mut ask = Ask { hub: "h", rid: 1, cmds: vec![] }; next(&f, &mut ask);
        assert_eq!(ask.cmds.len(), 1); assert!(ask.cmds[0].to_string().contains("onboard.cloud") && ask.cmds[0].to_string().contains("local"));
        let text = serde_json::to_string(&x.rows).unwrap().to_lowercase() + &BODY.to_lowercase();
        assert!(!text.contains("boat") && !text.contains("relay") && !text.contains("mtls"), "plain words only: {text}");
    }

    #[test] fn staying_local_is_done_and_says_chosen() {
        let mut st = crate::state::State::default(); st.settings.insert(CHOICE.into(), "local".into());
        let i = info(json!({"connected": false}), json!({"signedIn": false})); let f = Facts::of(&st, &i);
        let x = step(&f, &json!({}));
        assert!(x.done); assert!(s(&x.rows[1], "note").starts_with("Chosen\n")); assert!(x.rows[1]["buttons"].as_array().unwrap().is_empty());
        assert!(acts(&x).contains(&"ob-cloud-signin:github".to_string()), "the account is still offered");
        let mut ask = Ask { hub: "h", rid: 1, cmds: vec![] }; next(&f, &mut ask); assert!(ask.cmds.is_empty());
    }

    #[test] fn a_sign_in_in_flight_shows_its_page_and_cancel() {
        let st = crate::state::State::default();
        let i = info(json!({"connected": false}), json!({"signedIn": false, "login": {"url": "https://cloud.example.com/v1/signup/start?x=1"}, "err": ""})); let f = Facts::of(&st, &i);
        let x = step(&f, &json!({}));
        assert_eq!(labels(&x), ["Finish signing in", "Stay local"]);
        assert_eq!(acts(&x)[..2], ["open-url:https://cloud.example.com/v1/signup/start?x=1".to_string(), "ob-cloud-cancel:".to_string()]);
        assert_eq!(open_url(&i), "https://cloud.example.com/v1/signup/start?x=1");
        let mut ask = Ask { hub: "h", rid: 1, cmds: vec![] };
        assert!(act(&f, &json!({}), "ob-cloud-cancel", "", &mut ask).is_some() && ask.cmds[0].to_string().contains("enterprise-login-cancel"));
        // a sign-in that failed says why, and offers the account again
        let i = info(json!({"connected": false}), json!({"signedIn": false, "err": "Enterprise sign-in timed out"})); let f = Facts::of(&st, &i);
        let x = step(&f, &json!({}));
        assert_eq!(labels(&x), ["Sign in or create an account", "The sign-in did not finish", "Stay local"]); assert_eq!(x.rows[1]["tone"], "warn");
    }

    #[test] fn signed_in_says_who_and_what_the_account_gives() {
        let st = crate::state::State::default();
        let i = info(json!({"connected": true, "email": "alex@example.com", "org_name": "Lab"}), json!({"signedIn": true, "autolink": {"enabled": true, "state": "connected"}})); let f = Facts::of(&st, &i);
        let x = step(&f, &json!({}));
        assert!(x.done); assert_eq!(labels(&x), ["Your account", "This computer", "Your phone", "Always-on Cloud VM"]);
        assert_eq!(s(&x.rows[0], "note"), "Signed in as alex@example.com (Lab)."); assert!(s(&x.rows[1], "note").starts_with("Linked to your account."));
        assert_eq!(acts(&x), ["ob-open-accounts:"], "no sign-in buttons once signed in");
        // a server that does not link desktops, and a copy hub (no `autolink` at all): no line about this computer, and no error
        for hub in [json!({"signedIn": true, "autolink": {"enabled": true, "state": "disabled_on_server", "reason": "x"}}), json!({"signedIn": true})] {
            let i = info(json!({"connected": true, "email": "alex@example.com"}), hub); let f = Facts::of(&st, &i);
            let x = step(&f, &json!({}));
            assert_eq!(labels(&x), ["Your account", "Your phone", "Always-on Cloud VM"]); assert!(x.rows.iter().all(|r| r["tone"].is_null()));
        }
        assert_eq!(link_note("unlinked"), Some("Not linked. Link it in Settings, Accounts."));
        assert_eq!(link_note("error"), Some("Not linked yet. Settings, Accounts says why."));
    }
}
