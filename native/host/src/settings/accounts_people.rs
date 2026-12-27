//! Accounts by person (the `accounts` answer's `people`, the phones' `accounts.page` `people`): one entry per account, titled by its email, holding each login of it
//! (the provider CLI's own login, an added account, a sync token; Claude and Codex) with its state, its holds and a bar per limit window. The same email twice is
//! one entry; the CLI's login and an added account of the same identity (`sameAsDefault`) are one login. The desktop's Settings › Accounts and the phones'
//! Accounts & Usage draw these entries as they are: the hub decides who is who, what is held and each bar's share and tone (accounts_phone.rs `bars`).
use serde_json::{json, Value};
use super::accounts_phone::{bars, limit_lines, state_line, PROVIDERS};

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn provider_title(provider: &str, sync: bool) -> &'static str { if sync { "Claude (sync)" } else if provider == "codex" { "Codex" } else { "Claude" } }
/// What a gateway account's entry says under it: where it sends its requests and that it has no limits to read (the gateway bills them), or why it is not working.
pub fn gateway_note(p: &Value) -> String {
    let m = s(p, "message"); if s(p, "state") != "connected" && !m.is_empty() { return m.to_string() }
    let host = super::accounts_io::gateway_host(s(p, "baseUrl"));
    let n = p["catalog"].as_array().map_or(0, Vec::len);
    format!("API gateway{}: billed by the gateway, no usage limits to read{}", if host.is_empty() { String::new() } else { format!(" at {host}") }, if n > 0 { format!(" · {n} models") } else { String::new() })
}
/// Who a profile is: its verified email, else its label when that is an email (an account still signing in), else nobody yet.
fn email_of(p: &Value) -> String {
    let e = s(&p["identity"], "email"); if !e.is_empty() { return e.to_string() }
    let l = s(p, "label"); if l.contains('@') && !l.contains(' ') { l.to_string() } else { String::new() }
}
/// The account a Codex login names: it says no organization, and one email can have two accounts, each with its limits. "" for another provider, whose organization tells.
fn codex_account<'a>(provider: &str, who: &'a Value) -> &'a str { if provider == "codex" { s(who, "account") } else { "" } }
/// An account's name in the usage history (usage_history.rs `hist_key`), under its people entry's key.
fn hist(provider: &str, key: &str, org: &str, account: &str) -> String { super::usage_history::hist_key(provider, key, if org.is_empty() { account } else { org }) }
/// An added account's name in the usage history: the one its login in `people` has.
pub fn hist_of(p: &Value) -> String {
    let e = email_of(p);
    hist(s(p, "provider"), &if e.is_empty() { format!("id:{}", s(p, "id")) } else { e.to_lowercase() }, s(&p["identity"], "org"), codex_account(s(p, "provider"), &p["identity"]))
}
/// The default for new threads of a provider: `(profile id, epoch)`, ("", 0) for the CLI's own login.
fn default_of(snap: &Value, provider: &str) -> (String, u64) {
    let d: Value = serde_json::from_str(s(&snap["defaults"], provider)).unwrap_or(Value::Null);
    (s(&d, "id").to_string(), d["epoch"].as_u64().unwrap_or(0))
}
/// What an account says when new threads were to start on it and do not: it was signed in again since, and nothing proves that it is the same login ([`outdated`]).
pub const OUTDATED: &str = "New threads do not start on this account: it was signed in again since.";
/// The saved default for new threads names this account under an earlier number. Only the person can say that it is still the one.
pub fn outdated(snap: &Value, p: &Value) -> bool {
    let (id, epoch) = default_of(snap, s(p, "provider"));
    !id.is_empty() && s(p, "id") == id && s(p, "state") == "connected" && p["epoch"].as_u64().unwrap_or(0) != epoch
}
fn windows(al: &Value) -> usize { al["windows"].as_array().map_or(0, |w| w.iter().filter(|w| w["used_percent"].as_f64().is_some() || w["used_permille"].as_f64().is_some()).count()) }

/// People: the entries in order (the CLI's own logins first, then the added accounts as they were saved), each `{key, title, logins:[…]}`.
/// A login: `{provider, title, kind: cli|account|sync, profile, epoch, plan, org, state, line, tone, hold, out, default, bars, note, also}`; `profile` "" is the CLI's own
/// login with no added account of it (no account page, no sign-in buttons), `also` the labels of added accounts folded into it, `at` when its bars were read,
/// `hist` the account's name in the usage history (usage_history.rs): `<hist>/<bar.window>` is the id of that bar's line in the charts.
pub fn people(snap: &Value, zone: &str, now: u64) -> Vec<Value> {
    let holds = &snap["holds"];
    let mut entries: Vec<(String, String, Vec<Value>)> = vec![];
    let mut put = |key: String, title: String, login: Value| {
        let i = match entries.iter().position(|e| e.0 == key) { Some(i) => i, None => { entries.push((key, title, vec![])); entries.len() - 1 } };
        let logins = &mut entries[i].2;
        // one login per provider, kind and organization: the same account added twice is counted once, the one with a reading kept;
        // two organizations (Codex: two accounts) under one email stay separate (an unknown one still folds as before, #1657)
        let same_org = |l: &Value| ["org", "acct"].iter().all(|k| {
            let (a, b) = (s(l, k), s(&login, k));
            a.is_empty() || b.is_empty() || a.eq_ignore_ascii_case(b)
        });
        if let Some(j) = logins.iter().position(|l| l["provider"] == login["provider"] && l["kind"] == login["kind"] && same_org(l)) {
            let keep_new = login["bars"].as_array().map_or(0, Vec::len) > logins[j]["bars"].as_array().map_or(0, Vec::len)
                || (login["state"] == "connected" && logins[j]["state"] != "connected");
            let mut also: Vec<Value> = logins[j]["also"].as_array().cloned().unwrap_or_default();
            let (gone, mut kept) = if keep_new { (logins[j].clone(), login) } else { (login, logins[j].clone()) };
            for k in ["org", "acct"] { if s(&kept, k).is_empty() && !s(&gone, k).is_empty() { kept[k] = gone[k].clone(); } }
            let name = s(&gone, "label").to_string(); if !name.is_empty() && !also.contains(&json!(name)) { also.push(json!(name)) }
            kept["default"] = json!(kept["default"] == true || gone["default"] == true);
            if kept["hold"] == "" && gone["hold"] != "" { kept["hold"] = gone["hold"].clone(); kept["out"] = json!(true) }
            kept["also"] = json!(also); logins[j] = kept;
        } else { logins.push(login) }
    };
    let profiles = snap["profiles"].as_array().cloned().unwrap_or_default();
    // the CLI's own logins, with the added account of the same identity folded in (its id carries the buttons, its reading counts when the CLI's has none)
    for pv in PROVIDERS {
        let d = &snap["default_login"][*pv];
        if d.is_null() || (s(d, "state").is_empty() && s(d, "email").is_empty()) { continue }
        let twin = profiles.iter().find(|p| s(p, "provider") == *pv && p["sameAsDefault"] == true);
        let own = if *pv == "claude" { &snap["default_allowance"] } else { &snap["default_allowance_codex"] };
        // a reading says whose it is: right after another person signed in, the last one's is still here, and is not theirs
        let whose = s(own, "email"); let own = if whose.is_empty() || s(d, "email").is_empty() || whose.eq_ignore_ascii_case(s(d, "email")) { own } else { &Value::Null };
        let al = match twin { Some(t) if windows(&t["allowance"]) > windows(own) => &t["allowance"], _ => own };
        let email = s(d, "email").to_string();
        let (state, line, tone) = match s(d, "state") {
            "known" => ("connected", "connected", "ok"),
            "signed-out" => ("disconnected", "signed out", "dim"),
            _ => { let r = s(d, "reason"); ("unchecked", if r.is_empty() { "not checked yet" } else { r }, "dim") }
        };
        // A detected CLI can have no email or quota (custom provider, API key, signed out or unreadable).
        // Keep its own row distinct from profiles added in Backplane.
        let tid = twin.map(|t| s(t, "id")).unwrap_or("");
        // a hold on the login (Claude's CLI login is "") or on the added account of it: one account, out once
        let keys: Vec<&str> = if *pv == "claude" { vec!["", tid] } else { vec![tid] };
        let hold = keys.iter().filter(|k| !k.is_empty() || *pv == "claude").find_map(|k| holds[*k]["text"].as_str()).unwrap_or("").to_string();
        let (did, de) = default_of(snap, pv);
        let default = did.is_empty() || (!tid.is_empty() && did == tid && twin.map_or(false, |t| t["epoch"].as_u64().unwrap_or(0) == de));
        let note = if twin.is_some_and(|t| outdated(snap, t)) { OUTDATED.into() } else if twin.is_some_and(|t| s(t, "message") == super::accounts_io::NO_ANSWER) { super::accounts_io::NO_ANSWER.into() } else if windows(al) > 0 { String::new() } else { let l = limit_lines(&json!({"allowance":al,"state":state}), zone, now); l.first().cloned().unwrap_or_else(|| if state == "connected" { "Usage unavailable".into() } else { String::new() }) };
        let also: Vec<Value> = twin.map(|t| s(t, "label")).filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case(&email)).map(|l| vec![json!(l)]).unwrap_or_default();
        let org = { let o = s(d, "org"); if !o.is_empty() { o } else { twin.map(|t| s(&t["identity"], "org")).unwrap_or("") } };
        let acct = { let a = codex_account(pv, d); if !a.is_empty() { a } else { twin.map(|t| codex_account(pv, &t["identity"])).unwrap_or("") } };
        let login = json!({"provider":pv,"acct":acct,"title":provider_title(pv, false),"kind":"cli","profile":tid,"epoch":twin.map_or(0, |t| t["epoch"].as_u64().unwrap_or(0)),"plan":s(d, "plan"),"org":org,
            "state":state,"line":line,"tone":tone,"hold":hold,"out":!hold.is_empty(),"default":default,"bars":bars(al, !hold.is_empty(), zone, now),"at":al["at"].as_u64().unwrap_or(0),"note":note,"also":also,"label":""});
        let key = if email.is_empty() { format!("cli:{pv}") } else { email.to_lowercase() };
        put(key, if email.is_empty() { format!("{} CLI login", provider_title(pv, false)) } else { email }, login);
    }
    for p in profiles.iter().filter(|p| p["sameAsDefault"] != true) {
        let (id, pv, state) = (s(p, "id"), s(p, "provider"), s(p, "state"));
        let sync = s(p, "kind") == super::accounts_io::SYNC;
        let gateway = s(p, "kind") == super::accounts_io::GATEWAY;
        let (line, tone) = state_line(state);
        let hold = s(&holds[id], "text").to_string();
        let (did, de) = default_of(snap, pv);
        let al = &p["allowance"];
        let note = if outdated(snap, p) { OUTDATED.into() } else if gateway { gateway_note(p) } else if s(p, "message") == super::accounts_io::NO_ANSWER { super::accounts_io::NO_ANSWER.into() } else if windows(al) > 0 { String::new() } else { limit_lines(p, zone, now).first().cloned().unwrap_or_else(|| if state == "connected" { "Usage unavailable".into() } else { String::new() }) };
        let title = if gateway { if pv == "codex" { "Codex (gateway)" } else { "Claude (gateway)" } } else { provider_title(pv, sync) };
        let login = json!({"provider":pv,"acct":codex_account(pv, &p["identity"]),"title":title,"kind":if gateway { "gateway" } else if sync { "sync" } else { "account" },"profile":id,"epoch":p["epoch"].as_u64().unwrap_or(0),"plan":s(&p["identity"], "plan"),"org":s(&p["identity"], "org"),
            "state":state,"line":line,"tone":tone,"hold":hold,"out":!hold.is_empty(),"default":did == id && de == p["epoch"].as_u64().unwrap_or(0),"bars":bars(al, !hold.is_empty(), zone, now),"at":al["at"].as_u64().unwrap_or(0),"note":note,"also":[],"label":s(p, "label")});
        let email = email_of(p);
        let (key, title) = if email.is_empty() { (format!("id:{id}"), s(p, "label").to_string()) } else { (email.to_lowercase(), email) };
        put(key, title, login);
    }
    entries.into_iter().map(|(key, title, mut logins)| {
        // Claude before Codex, the CLI's login before an added one, a sync token, then a gateway
        let rank = |l: &Value| (if l["provider"] == "codex" { 1 } else { 0 }, match s(l, "kind") { "cli" => 0, "account" => 1, "sync" => 2, _ => 3 });
        logins.sort_by_key(|l| rank(l));
        // the provider's own id of the account goes no further than here
        for l in &mut logins { let acct = l.as_object_mut().and_then(|l| l.remove("acct")).unwrap_or(Value::Null); l["hist"] = json!(hist(s(l, "provider"), &key, s(l, "org"), acct.as_str().unwrap_or(""))) }
        json!({"key":key,"title":title,"logins":logins})
    }).chain(super::provider_usage::people(&snap["others"], zone, now)).collect() // then each provider without accounts, with its own reading or what was seen (#1337)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn an_account_with_no_one_yet_stands_alone_and_a_signed_out_cli_is_said() {
        let s = json!({"profiles":[{"id":"n","provider":"claude","label":"Spare","state":"disconnected","epoch":1,"identity":{}}],
            "default_login":{"claude":{"state":"signed-out"}},"defaults":{},"holds":{}});
        let p = people(&s, "", 0);
        assert_eq!(p.len(), 2);
        let cli = p.iter().find(|e| e["key"] == "cli:claude").unwrap();
        assert_eq!((cli["title"].as_str().unwrap(), cli["logins"][0]["state"].as_str().unwrap(), cli["logins"][0]["line"].as_str().unwrap()), ("Claude CLI login", "disconnected", "signed out"));
        let saved = p.iter().find(|e| e["key"] == "id:n").unwrap();
        assert_eq!((saved["title"].as_str().unwrap(), saved["logins"][0]["line"].as_str().unwrap()), ("Spare", "not signed in"));
    }
    #[test] fn a_codex_cli_without_an_email_stays_visible_beside_saved_profiles() {
        let reason = "Codex uses a custom provider that does not require OpenAI sign-in";
        let snap = json!({"profiles":[{"id":"work","provider":"codex","label":"Work","state":"connected","epoch":1,"identity":{"email":"work@example.com"}}],
            "default_login":{"codex":{"state":"unknown","reason":reason},"claude":{"state":"known","email":"a@example.com"}}});
        let p = people(&snap, "", 0);
        let cli = p.iter().find(|e| e["key"] == "cli:codex").expect("custom-provider Codex CLI stays visible");
        assert_eq!(cli["title"], "Codex CLI login");
        let login = &cli["logins"][0];
        assert_eq!((login["kind"].as_str(), login["provider"].as_str(), login["profile"].as_str()), (Some("cli"), Some("codex"), Some("")));
        assert_eq!((login["state"].as_str(), login["line"].as_str(), login["tone"].as_str()), (Some("unchecked"), Some(reason), Some("dim")));
        assert_eq!(login["bars"], json!([]));
        assert!(p.iter().any(|e| e["key"] == "work@example.com" && e["logins"][0]["profile"] == "work"));
        // an unknown CLI login with an empty reason falls back to a non-empty status line, and an empty object is skipped
        let empty_reason = people(&json!({"profiles":[],"default_login":{"codex":{"state":"unknown"},"claude":{}}}), "", 0);
        assert_eq!(empty_reason.len(), 1);
        assert_eq!(empty_reason[0]["logins"][0]["line"], "not checked yet");
        // when the CLI login matches an added account's identity, it folds into one login without duplicating
        let same = json!({"profiles":[{"id":"work","provider":"codex","label":"Work","state":"connected","epoch":1,"sameAsDefault":true,"identity":{"email":"work@example.com"}}],
            "default_login":{"codex":{"state":"known","email":"work@example.com","plan":"plus"}}});
        let p = people(&same, "", 0);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0]["key"], "work@example.com");
        assert_eq!(p[0]["logins"].as_array().unwrap().len(), 1);
        assert_eq!((p[0]["logins"][0]["kind"].as_str(), p[0]["logins"][0]["profile"].as_str()), (Some("cli"), Some("work")));
    }
    #[test] fn a_check_without_an_answer_is_said_beside_the_accounts_bars() {
        let mut p = json!({"id":"n","provider":"claude","label":"Work","state":"connected","epoch":2,"identity":{"email":"sam@example.com"},"message":"","allowance":{"state":"ok","at":100,"windows":[{"scope":"five_hour","used_percent":10.0}]}});
        let of = |p: &Value| people(&json!({"profiles":[p]}), "", 200)[0]["logins"][0].clone();
        assert_eq!(of(&p)["note"], ""); p["message"] = json!(super::super::accounts_io::NO_ANSWER); let l = of(&p);
        assert_eq!((&l["note"], &l["line"], l["bars"].as_array().unwrap().len()), (&json!(super::super::accounts_io::NO_ANSWER), &json!("connected"), 1));
    }
    #[test] fn an_account_new_threads_no_longer_start_on_says_so_with_one_press_to_use_it() {
        let snap = |epoch: u64, state: &str| json!({"profiles":[{"id":"w","provider":"claude","label":"Work","state":state,"epoch":8,"identity":{"email":"me@example.com"},"allowance":{"provider":"claude","state":"ok","at":100,"windows":[{"scope":"five_hour","used_percent":10}]}},
            {"id":"x","provider":"claude","label":"Other","state":"connected","epoch":2,"identity":{"email":"x@example.com"}}],"defaults":{"claude":json!({"id":"w","epoch":epoch}).to_string()},"holds":{}});
        let note = |v: &Value, i: usize| people(v, "", 200)[i]["logins"][0]["note"].as_str().unwrap().to_string();
        let view = |v: &Value, id: &str| super::super::accounts_phone::view(v, id, "", 200).unwrap();
        let has = |v: &Value| v["actions"].as_array().unwrap().iter().any(|a| a["action"] == "default");
        let old = snap(2, "connected"); assert_eq!(note(&old, 0), OUTDATED); assert_ne!(note(&old, 1), OUTDATED);
        assert_eq!((view(&old, "w")["message"].as_str().unwrap(), has(&view(&old, "w")), has(&view(&old, "x"))), (OUTDATED, true, false));
        let now = snap(8, "connected"); assert_eq!(note(&now, 0), ""); assert_eq!((view(&now, "w")["message"].as_str().unwrap(), has(&view(&now, "w"))), ("", false));
        assert!(!has(&view(&snap(2, "expired"), "w")), "signed in first");
        // a browser's page shows no default: neither the line nor the button
        let web = crate::data::ext::for_browser(json!({"account":view(&old, "w")})); assert_eq!((web["account"]["message"].as_str().unwrap(), has(&web["account"])), ("", false));
        let en = include_str!("../../../../i18n/en.msg"); assert!(en.contains(&format!("accounts.default.outdated = {OUTDATED}\n")), "the catalog's words");
    }
    #[test] fn a_reading_is_of_the_account_it_was_read_of() {
        let al = |email: &str, used: u64| json!({"provider":"codex","state":"stale","at":100,"email":email,"windows":[{"scope":"codex","window_minutes":300,"used_percent":used}]});
        let snap = |who: &str, account: &str, al: Value| json!({"default_login":{"codex":{"state":"known","email":who,"account":account}},"default_allowance_codex":al,
            "profiles":[{"id":"b","provider":"codex","label":"Work","state":"connected","epoch":1,"sameAsDefault":false,"identity":{"email":"sam@example.com","account":"acct-2"},"allowance":al.clone()}]});
        // one email, two accounts: two names in the history, and neither says the account's id
        let p = people(&snap("sam@example.com", "acct-1", al("sam@example.com", 40)), "", 200); let l = p[0]["logins"].as_array().unwrap();
        assert_eq!(l.len(), 2); assert_ne!(l[0]["hist"], l[1]["hist"]); assert!(!json!(p).to_string().contains("acct-"), "{p:?}");
        assert_eq!(l[1]["hist"], json!(hist_of(&json!({"id":"b","provider":"codex","identity":{"email":"sam@example.com","account":"acct-2"}}))), "its own page has the same line");
        // two added accounts of one email are two logins as well; the same one added twice is one
        let added = |id: &str, account: &str| json!({"id":id,"provider":"codex","label":id,"state":"connected","epoch":1,"identity":{"email":"sam@example.com","account":account}});
        let p = people(&json!({"profiles":[added("a", "acct-1"), added("b", "acct-2"), added("c", "acct-1")]}), "", 200); let l = p[0]["logins"].as_array().unwrap();
        assert_eq!(l.iter().map(|l| s(l, "profile")).collect::<Vec<_>>(), ["a", "b"]); assert_ne!(l[0]["hist"], l[1]["hist"]);
        // somebody else signed in and their limits did not come: the last one's are not shown as theirs
        let p = people(&snap("sam@example.com", "acct-1", al("alex@example.com", 40)), "", 200); let cli = &p[0]["logins"][0];
        assert_eq!((cli["kind"].as_str(), cli["bars"].clone(), cli["at"].clone()), (Some("cli"), json!([]), json!(0)));
        assert_eq!(people(&snap("Sam@Example.com", "", al("sam@example.com", 40)), "", 200)[0]["logins"][0]["bars"].as_array().map(Vec::len), Some(1), "the same email in any case");
    }
    #[test] fn one_email_in_two_organizations_is_two_logins() {
        let acct = |id: &str, label: &str, org: &str| json!({"id":id,"provider":"claude","label":label,"state":"connected","epoch":1,"identity":{"email":"person@example.com","plan":"pro","org":org}});
        let s = json!({"profiles":[acct("a", "person@example.com", "org-1"), acct("b", "Work", "org-2"), acct("c", "Again", "ORG-1")]});
        let p = people(&s, "", 0);
        assert_eq!(p.len(), 1);
        let logins = p[0]["logins"].as_array().unwrap();
        assert_eq!(logins.len(), 2);
        assert_eq!((logins[0]["profile"].as_str().unwrap(), logins[0]["org"].as_str().unwrap(), logins[0]["also"].clone()), ("a", "org-1", json!(["Again"])));
        assert_eq!((logins[1]["profile"].as_str().unwrap(), logins[1]["label"].as_str().unwrap(), logins[1]["org"].as_str().unwrap(), logins[1]["also"].clone()), ("b", "Work", "org-2", json!([])));
    }
}
