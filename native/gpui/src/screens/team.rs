//! Settings → Enterprise once you are signed in: a row of tabs, Account | Members | Orders | Home. Account is the sign-in card
//! (enterprise.rs); the others draw what the hub's `<area>.<verb>` ops answer (docs/enterprise-app.md). Every answer has one `state`, drawn the
//! same way in each tab by `state_line`: this file decides nothing about who may see what.
use super::{accounts::button, kit};
use crate::{hub::Command, i18n::{t, tf, trs}, scale::tpx, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::collections::HashMap;

/// The answers' ids (`Event::Answer`).
const TAG: u64 = 0x7465 << 48;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[allow(dead_code)] // a tab left out of TABS
pub enum Tab { #[default] Account, Members, Orders, Home, Libraries }
/// The tabs a person gets. One that is not in here is not drawn and asks nothing: leaving a tab out of a build is taking its word out of this line.
/// Libraries waits for its check against a real server.
pub const TABS: &[Tab] = &[Tab::Account, Tab::Members, Tab::Orders, Tab::Home];

impl Tab {
    fn key(self) -> &'static str { match self { Tab::Account => "team.tab.account", Tab::Members => "team.tab.members", Tab::Orders => "team.tab.orders", Tab::Home => "team.tab.home", Tab::Libraries => "team.tab.libraries" } }
    /// What fills the tab. Account is the sign-in card's own.
    fn op(self) -> &'static str { match self { Tab::Account => "", Tab::Members => "teams.overview", Tab::Orders => "orders.list", Tab::Home => "home.get", Tab::Libraries => "libraries.get" } }
}

#[derive(Default)]
pub struct Team {
    pub tab: Tab,
    /// The last answer of each tab.
    seen: HashMap<Tab, Value>,
    /// What was asked and not answered: id, tab.
    asked: Vec<(u64, Tab)>,
    /// A press that changed something and was refused: said until the next press.
    note: String,
    /// The account `seen` belongs to (`whose`).
    whose: String,
    next: u64,
    /// The Libraries tab's search.
    pub libs: super::enterprise_libs::Libs,
}

impl Team {
    fn waits(&self, tab: Tab) -> bool { self.asked.iter().any(|a| a.1 == tab) }
}

pub(super) fn ask(this: &mut Backplane, tab: Tab, params: Value) {
    let team = &mut this.screens.acct.team;
    team.next += 1;
    let id = TAG + team.next;
    team.note.clear();
    team.asked.push((id, tab));
    if this.tx.try_send(Command::Ask("enterprise".into(), params, id)).is_err() {
        this.screens.acct.team.asked.retain(|a| a.0 != id);
        this.screens.acct.team.note = t("enterprise.err.hub.unreachable");
    }
}

fn load(this: &mut Backplane, tab: Tab) {
    if tab.op().is_empty() || this.screens.acct.team.waits(tab) { return }
    let q = if tab == Tab::Libraries { this.screens.acct.team.libs.question() } else { json!({"op": tab.op()}) };
    ask(this, tab, q);
}

pub fn answered(this: &mut Backplane, id: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    let team = &mut this.screens.acct.team;
    let Some(i) = team.asked.iter().position(|a| a.0 == id) else { return id >> 48 == TAG >> 48 };
    let (_, tab) = team.asked.remove(i);
    take(team, tab, reply);
    cx.notify();
    true
}

/// A refused change keeps what the tab shows and says why over it; anything else is what the tab shows now.
fn take(team: &mut Team, tab: Tab, reply: &Value) {
    let r = &reply["result"];
    if reply["ok"] == false || !r.is_object() {
        team.note = trs(reply["error"].as_str().unwrap_or("The hub did not answer. Try again.")); // i18n-ok: drawn through trs
        return;
    }
    if r["op"] != tab.op() && r["state"] != "ok" {
        team.note = words(r);
        return;
    }
    team.seen.insert(tab, r.clone());
}

/// Whose data the tabs show, and whether the server still takes the sign-in.
fn whose(v: &Value) -> String {
    if !super::enterprise::is_connected(v) { return String::new() }
    let out = matches!(v["connection_status"].as_str(), Some("expired" | "not_allowed"));
    format!("{}\n{}\n{}\n{out}", string(v, "url"), string(v, "org_slug"), string(v, "email"))
}
/// The hub's sign-in status came: another account or a sign-in that ended leaves nothing of the old one on screen.
pub fn session(this: &mut Backplane) {
    let now = whose(&this.screens.acct.enterprise.view);
    let team = &mut this.screens.acct.team;
    if team.whose == now { return }
    *team = Team { tab: team.tab, next: team.next, whose: now, libs: std::mem::take(&mut team.libs), ..Default::default() };
    if team.whose.is_empty() { team.tab = Tab::Account } else { let tab = team.tab; load(this, tab); }
}
/// Something of Enterprise changed in the hub: the open tab is read again. Only over a good answer: a refused one is itself such a change.
pub fn changed(this: &mut Backplane) {
    let tab = this.screens.acct.team.tab;
    if this.screens.acct.team.seen.get(&tab).is_some_and(|a| a["state"] == "ok") { load(this, tab); }
}

/// What a state says to a person. "" when there is nothing to say.
fn words(a: &Value) -> String {
    let org = string(a, "org");
    match a["state"].as_str().unwrap_or("error") {
        "ok" => String::new(),
        "signed_out" => t("team.state.signedout"),
        "offline" => t("team.state.offline"),
        "not_allowed" if org.is_empty() => t("team.state.notallowed"),
        "not_allowed" => tf("team.state.notallowed.org", &[("org", (&org).into())]),
        "not_offered" => t("team.state.notoffered"),
        _ => { let m = string(a, "message"); if m.is_empty() { t("team.state.error") } else { trs(&m) } }
    }
}
/// Its colour, and whether trying again can help.
fn tone(a: &Value) -> (&'static str, bool) {
    match a["state"].as_str().unwrap_or("error") { "ok" => ("ok", false), "offline" => ("warn", true), "signed_out" => ("warn", false), "not_allowed" | "not_offered" => ("line", false), _ => ("bad", true) }
}

pub(super) fn small(light: bool, tok: &str, s: impl Into<SharedString>) -> Div { div().min_w_0().text_size(tpx(12.)).text_color(theme::color(light, tok)).child(s.into()) }

fn state_line(cx: &mut Context<Backplane>, light: bool, tab: Tab, a: &Value) -> Option<AnyElement> {
    let say = words(a);
    if say.is_empty() { return None }
    let (tok, again) = tone(a);
    let old = a["fetched_at"].as_u64().filter(|at| *at > 0 && !a["data"].is_null());
    let mut col = div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(small(light, "text", say));
    if let Some(at) = old { col = col.child(small(light, "dim", tf("team.state.asof", &[("ago", ago(at, now_ms()).into())]))); }
    let mut row = div().id("team-state").p_2().flex().items_center().gap_3().bg(theme::color(light, "raise")).border_l_2().border_color(theme::color(light, tok)).child(col);
    if a["state"] == "signed_out" {
        row = row.child(button(cx, light, "team-signin".into(), &t("team.signin"), true, false, |this, _| this.screens.acct.team.tab = Tab::Account));
    } else if again {
        row = row.child(button(cx, light, "team-retry".into(), &t("team.retry"), false, false, move |this, _| load(this, tab)));
    }
    Some(row.into_any_element())
}

/// How long ago, in whole minutes, hours or days.
fn ago(at: u64, now: u64) -> String {
    let m = now.saturating_sub(at) / 60_000;
    if m < 1 { t("team.ago.now") } else if m < 120 { tf("team.ago.minutes", &[("n", m.into())]) } else if m < 2880 { tf("team.ago.hours", &[("n", (m / 60).into())]) } else { tf("team.ago.days", &[("n", (m / 1440).into())]) }
}
fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) }
/// The day of a server time (RFC 3339), as it is written there.
fn day(v: &Value) -> String { v.as_str().and_then(|s| s.get(..10)).unwrap_or("").to_string() }

/// An id of the server's (`order_approver`) through the catalog, or as words when the catalog does not know it yet.
fn named(prefix: &str, id: &str) -> String {
    let key = format!("{prefix}.{}", id.replace('_', "."));
    let s = t(&key);
    if s != key { return s }
    let mut w = id.replace('_', " ");
    if let Some(f) = w.get_mut(..1) { f.make_ascii_uppercase(); }
    w
}

/// Only a plain https address (or this computer's) opens in the browser.
fn portal(url: &Value) -> Option<String> { url.as_str().filter(|u| super::enterprise::is_safe_auth_url(u)).map(str::to_string) }
fn portal_button(cx: &mut Context<Backplane>, light: bool, id: &str, label: &str, url: Option<String>) -> Option<AnyElement> {
    let url = url?;
    Some(button(cx, light, id.to_string(), label, false, false, move |_, cx| cx.open_url(&url)))
}

/// One line of a list: what it is, what is said of it, and its short facts at the right.
pub(super) fn line(light: bool, id: String, title: String, sub: String, facts: Vec<(String, &'static str)>, last: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut row = div().id(SharedString::from(id)).px_3().py_2().flex().flex_wrap().items_center().gap_3().when(!last, |d| d.border_b_1().border_color(c("line")))
        .child(div().flex_1().min_w(px(180.)).flex().flex_col().gap(px(2.))
            .child(kit::one_line(title).text_size(tpx(13.)).text_color(c("text")))
            .when(!sub.is_empty(), |d| d.child(kit::one_line(sub).text_size(tpx(12.)).text_color(c("dim")))));
    for (s, tok) in facts.into_iter().filter(|f| !f.0.is_empty()) { row = row.child(div().flex_shrink_0().text_size(tpx(12.)).text_color(c(tok)).child(s)); }
    row.into_any_element()
}
pub(super) fn list(light: bool, rows: Vec<AnyElement>) -> AnyElement {
    div().bg(theme::color(light, "panel")).border_1().border_color(theme::color(light, "line")).flex().flex_col().children(rows).into_any_element()
}
pub(super) fn empty(light: bool, s: String) -> AnyElement { small(light, "dim", s).p_3().into_any_element() }
pub(super) fn bar(items: Vec<Option<AnyElement>>) -> Option<AnyElement> {
    let items: Vec<AnyElement> = items.into_iter().flatten().collect();
    (!items.is_empty()).then(|| div().pt_2().flex().flex_wrap().gap_2().children(items).into_any_element())
}

fn members(cx: &mut Context<Backplane>, light: bool, d: &Value) -> Vec<AnyElement> {
    let mut out = vec![];
    let me = &d["me"];
    let who = |m: &Value| { let n = string(m, "display_name"); let e = string(m, "email"); if n.is_empty() { (e, String::new()) } else { (n, e) } };
    let facts = |m: &Value| {
        let status = m["status"].as_str().unwrap_or("active");
        vec![
            (named("team.seat", m["seat_tier"].as_str().unwrap_or("")), "dim"),
            (named("team.role", m["role"].as_str().unwrap_or("")), "text"),
            (if status == "active" { String::new() } else { named("team.member", status) }, "warn"),
        ]
    };
    let Some(all) = d["members"]["items"].as_array().filter(|_| !matches!(d["members"]["state"].as_str(), Some("not_allowed" | "not_offered"))) else {
        // Not theirs to read: their own line, and who can say more.
        let (a, b) = who(me);
        out.push(list(light, vec![line(light, "team-me".into(), a, b, facts(me), true)]));
        out.push(small(light, "dim", t("team.members.only.you")).pt_2().into_any_element());
        return out;
    };
    let seats = d["org"]["active_seats"].as_u64().filter(|n| *n > 0).unwrap_or(all.iter().filter(|m| m["status"] == "active").count() as u64);
    out.push(super::settings::section_micro_head(light, &t("team.tab.members"), Some(tf("team.members.seats", &[("n", seats.into())]))));
    let n = all.len();
    let rows = all.iter().enumerate().map(|(i, m)| {
        let (mut a, b) = who(m);
        if m["email"].is_string() && m["email"] == me["email"] { a = tf("team.members.you", &[("name", (&a).into())]); }
        line(light, format!("team-member-{i}"), a, b, facts(m), i + 1 == n)
    }).collect();
    out.push(list(light, rows));
    let open: Vec<&Value> = d["invitations"]["items"].as_array().into_iter().flatten().filter(|i| i["status"] == "pending").collect();
    if !open.is_empty() {
        out.push(super::settings::section_micro_head(light, &t("team.invitations"), None));
        let n = open.len();
        let rows = open.iter().enumerate().map(|(i, v)| line(light, format!("team-invite-{i}"), string(v, "email"), tf("team.invitations.until", &[("day", day(&v["expires_at"]).into())]), vec![(named("team.role", v["role"].as_str().unwrap_or("")), "text")], i + 1 == n)).collect();
        out.push(list(light, rows));
    }
    if d["me"]["can_manage_team"] == true { out.extend(bar(vec![portal_button(cx, light, "team-manage", &t("team.members.manage"), portal(&d["portal"]["members_url"]))])); }
    out
}

/// An amount in the smallest unit of its currency, as the server sends it.
fn money(cents: i64, currency: &str) -> String {
    let whole = matches!(currency.to_ascii_uppercase().as_str(), "JPY" | "KRW" | "VND" | "CLP"); // no smaller unit; i18n-ok: currency codes
    let cur = currency.to_ascii_uppercase();
    if whole { format!("{cents} {cur}") } else { format!("{}{}.{:02} {cur}", if cents < 0 { "-" } else { "" }, cents.abs() / 100, cents.abs() % 100) } // i18n-ok: an amount
}

/// Where an order is, and when it waits: for whom (the hub's `waitingOn`).
fn order_state(o: &Value) -> (String, &'static str) {
    match (o["waitingOn"].as_str(), o["state"].as_str().unwrap_or("")) {
        (Some("payment"), _) => (t("team.order.unpaid"), "warn"),
        (Some("requester"), _) => (t("team.order.confirm"), "warn"),
        (Some("request"), _) => (t("team.order.ask"), "warn"),
        (Some("approver"), _) => (t("team.orders.approval"), "warn"),
        (_, "cancelled") if o["buyItStatus"] == "refunded" => (t("team.order.refunded"), "text"),
        (_, state) => (named("team.order", state), "text"),
    }
}

fn orders(cx: &mut Context<Backplane>, light: bool, d: &Value) -> Vec<AnyElement> {
    let all = d["orders"].as_array().cloned().unwrap_or_default();
    let n = all.len();
    let rows = all.iter().enumerate().map(|(i, o)| {
        let (say, tok) = order_state(o);
        let sub = [string(o, "orderNumber"), string(o, "boardName"), string(o, "vendorName")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        line(light, format!("team-order-{i}"), string(o, "title"), sub, vec![
            (o["totalCents"].as_i64().filter(|c| *c > 0).map(|c| money(c, o["currency"].as_str().unwrap_or("USD"))).unwrap_or_default(), "dim"), // i18n-ok: a currency code
            (say, tok),
            (day(&o["updatedAt"]), "faint"),
        ], i + 1 == n)
    }).collect::<Vec<_>>();
    let mut out = vec![if n == 0 { list(light, vec![empty(light, t("team.orders.none"))]) } else { list(light, rows) }];
    out.extend(bar(vec![portal_button(cx, light, "team-orders-portal", &t("team.orders.portal"), portal(&d["portal_url"]))]));
    out
}

fn home(cx: &mut Context<Backplane>, light: bool, d: &Value, can: bool) -> Vec<AnyElement> {
    let h = &d["home"];
    let go = |cx: &mut Context<Backplane>, id: &str, key: &str, op: &'static str| can.then(|| button(cx, light, id.to_string(), &t(key), true, false, move |this, _| ask(this, Tab::Home, json!({"op": op}))));
    // What its hours cost stands over the press that starts them.
    let cost = match d["billing"].as_str() { Some("hourly") => Some(t("team.home.hourly")), Some("included") => Some(t("team.home.included")), _ => None }.map(|s| small(light, "dim", s).pt_2().into_any_element());
    if h.is_object() {
        let state = h["state"].as_str().unwrap_or("");
        let tok = match state { "online" => "ok", "failed" => "bad", "stopped" => "dim", _ => "warn" };
        let mut out = vec![list(light, vec![line(light, "team-home".into(), string(h, "name"), String::new(), vec![(named("team.home", state), tok)], false), small(light, "dim", trs(&string(h, "message"))).p_3().into_any_element()])];
        out.extend(cost.filter(|_| h["canStart"] == true));
        out.extend(bar(vec![if h["canStart"] == true { go(cx, "team-home-start", "team.home.start", "home.start") } else { None }]));
        return out;
    }
    let why = string(&d["refusal"], "message");
    let say = if d["requested"] == true { t("team.home.asked") } else if !why.is_empty() { trs(&why) } else { t("team.home.none") };
    let mut out = vec![list(light, vec![small(light, "dim", say).p_3().into_any_element()])];
    out.extend(cost.filter(|_| d["canCreate"] == true));
    out.extend(bar(vec![
        if d["canCreate"] == true { go(cx, "team-home-make", "team.home.make", "home.start") } else { None },
        if d["canRequest"] == true { go(cx, "team-home-ask", "team.home.request", "home.request") } else { None },
    ]));
    out
}

/// The whole of Settings → Enterprise above the hubs. Signed out it is the sign-in card alone.
pub fn page(cx: &mut Context<Backplane>, light: bool, ent: &super::enterprise::Enterprise, team: &Team) -> Vec<AnyElement> {
    if !super::enterprise::is_connected(&ent.view) { return super::enterprise::section(cx, light, ent) }
    let mut tabs = kit::track(light);
    for &tab in TABS {
        let seg = div().id(SharedString::from(tab.key())).px_3().py(px(3.)).text_size(tpx(12.)).child(t(tab.key()));
        tabs = tabs.child(kit::segment(light, seg, team.tab == tab).on_click(cx.listener(move |this, _, _, cx| { this.screens.acct.team.tab = tab; this.screens.acct.team.note.clear(); if tab == Tab::Libraries { super::enterprise_libs::open(this, cx); } load(this, tab); cx.notify(); })));
    }
    let mut out = vec![div().pb_3().flex().child(tabs).into_any_element()];
    if team.tab == Tab::Account { out.extend(super::enterprise::section(cx, light, ent)); return out }
    if !team.note.is_empty() { out.push(div().mb_2().p_2().bg(theme::color(light, "raise")).border_l_2().border_color(theme::color(light, "bad")).child(small(light, "text", team.note.clone())).into_any_element()); }
    let waits = team.waits(team.tab);
    let Some(a) = team.seen.get(&team.tab) else {
        if waits { out.push(div().p_3().flex().items_center().gap_2().child(kit::squinner(light, "team-wait", 14.)).child(small(light, "dim", t("team.loading"))).into_any_element()); }
        return out;
    };
    if let Some(l) = state_line(cx, light, team.tab, a) { out.push(div().mb_2().child(l).into_any_element()); }
    let d = &a["data"];
    if !d.is_object() { return out }
    out.extend(match team.tab { Tab::Members => members(cx, light, d), Tab::Orders => orders(cx, light, d), Tab::Home => home(cx, light, d, a["state"] == "ok" && !waits), Tab::Libraries => super::enterprise_libs::page(cx, light, &team.libs, d, waits), _ => vec![] });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui exports its own `test`

    #[test]
    fn an_order_says_whom_it_waits_for() {
        assert_eq!(order_state(&json!({"state": "ordered", "buyItStatus": "quoted", "waitingOn": "payment"})).0, t("team.order.unpaid"));
        assert_eq!(order_state(&json!({"state": "pending_approval", "waitingOn": "requester"})).0, t("team.order.confirm"));
        assert_eq!(order_state(&json!({"state": "pending_approval", "waitingOn": "request"})).0, t("team.order.ask"));
        assert_eq!(order_state(&json!({"state": "pending_approval", "waitingOn": "approver"})).0, t("team.orders.approval"));
        assert_eq!(order_state(&json!({"state": "cancelled", "buyItStatus": "refunded"})).0, t("team.order.refunded"));
        assert_eq!(order_state(&json!({"state": "ordered", "buyItStatus": "paid"})), (t("team.order.ordered"), "text"));
    }

    #[test]
    fn a_refused_change_leaves_the_list_and_says_why() {
        let mut team = Team::default();
        take(&mut team, Tab::Home, &json!({"ok": true, "result": {"op": "home.get", "state": "ok", "data": {"home": null}}}));
        take(&mut team, Tab::Home, &json!({"ok": true, "result": {"op": "home.start", "state": "not_allowed", "org": "Acme", "data": null}}));
        assert_eq!(team.seen[&Tab::Home]["op"], "home.get");
        assert!(team.note.contains("Acme"), "{}", team.note);
        // a change that worked answers with the whole state, which is shown
        take(&mut team, Tab::Home, &json!({"ok": true, "result": {"op": "home.start", "state": "ok", "data": {"home": {"state": "starting"}}}}));
        assert_eq!(team.seen[&Tab::Home]["data"]["home"]["state"], "starting");
    }

    #[test]
    fn another_account_or_an_ended_sign_in_is_someone_else() {
        let v = |email: &str, st: &str| json!({"connected": true, "url": "https://example.com", "org_slug": "acme", "email": email, "connection_status": st});
        assert_eq!(whose(&v("a@example.com", "connected")), whose(&v("a@example.com", "checking")));
        assert_eq!(whose(&v("a@example.com", "connected")), whose(&v("a@example.com", "offline")));
        assert_ne!(whose(&v("a@example.com", "connected")), whose(&v("b@example.com", "connected")));
        assert_ne!(whose(&v("a@example.com", "connected")), whose(&v("a@example.com", "expired")));
        assert_eq!(whose(&json!({"connected": false, "email": "a@example.com"})), "");
    }

    #[test]
    fn every_state_has_words_and_only_some_can_be_tried_again() {
        for (s, again) in [("signed_out", false), ("offline", true), ("not_allowed", false), ("not_offered", false), ("error", true)] {
            let a = json!({"state": s});
            assert!(!words(&a).is_empty() && !words(&a).starts_with("team."), "{s}: {}", words(&a));
            assert_eq!(tone(&a).1, again, "{s}");
        }
        assert_eq!(words(&json!({"state": "ok"})), "");
    }

    #[test]
    fn money_and_names_read_as_a_person_writes_them() {
        assert_eq!(money(123_405, "usd"), "1234.05 USD");
        assert_eq!(money(-5, "EUR"), "-0.05 EUR");
        assert_eq!(money(500, "JPY"), "500 JPY");
        assert_eq!(named("team.role", "something_new"), "Something new");
        assert_eq!(named("team.role", ""), "");
    }

    #[test]
    fn the_portal_opens_only_at_a_safe_address() {
        assert_eq!(portal(&json!("https://example.com/#/orders")).as_deref(), Some("https://example.com/#/orders"));
        for bad in ["http://example.com", "javascript:alert(1)", "https://a@b.com", ""] { assert!(portal(&json!(bad)).is_none(), "{bad}"); }
    }

    #[test]
    fn old_data_says_its_age() {
        let now = 10 * 86_400_000;
        assert!(ago(now - 5 * 60_000, now).contains('5'));
        assert!(ago(now - 3 * 3_600_000, now).contains('3'));
        assert!(ago(now - 4 * 86_400_000, now).contains('4'));
        assert!(!ago(now + 1, now).starts_with("team."));
    }

    #[test]
    fn every_role_seat_and_order_state_the_server_has_is_in_the_catalog() {
        for (p, ids) in [
            ("team.role", &["org_admin", "engineer", "librarian", "purchasing", "external_reviewer"][..]),
            ("team.seat", &["enterprise_full", "bot_only"]),
            ("team.member", &["invited", "suspended"]),
            ("team.order", &["draft", "quote_requested", "pending_approval", "ordered", "in_fabrication", "shipped", "delivered", "on_hold", "cancelled"]),
            ("team.home", &["starting", "online", "reconnecting", "stopping", "stopped", "restarting", "failed", "billing", "limit"]),
        ] {
            for id in ids { let k = format!("{p}.{}", id.replace('_', ".")); assert_ne!(t(&k), k); }
        }
    }
}
