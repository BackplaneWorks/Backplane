//! The project card: the hub's `fab.look` answer is kept in the session's `fab.*` info (`keep`), and `header` says what the thread's header offers from it.
use crate::state::State;
use serde_json::{json, Value};

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
/// Order.ordered
fn ordered(st: &str) -> bool { matches!(st, "paid" | "placed" | "shipped" | "delivered") }
fn ordered_word(st: &str) -> String { match st { "paid" => "paid, being placed".into(), "placed" => "in production".into(), o => o.into() } }
/// Card.ready.j with Card.ready.or
fn ready_line(r: &Value) -> String {
    let names: Vec<&str> = r["parts"].as_array().into_iter().flatten().map(|p| s(p, "name").trim()).filter(|n| !n.is_empty()).collect();
    let boards = r["boards"].as_u64().unwrap_or(0);
    let line = if !names.is_empty() { format!("Ready to order · {}", names.join(" · ")) } else if boards == 0 { String::new() } else { format!("Ready to order · {}", if boards == 1 { "the board".to_string() } else { format!("{boards} boards") }) };
    let note = s(r, "estimate_problems");
    let line = if note.is_empty() { line } else { format!("{note}. Check the fab files before ordering.") };
    let err = s(r, "error");
    let line = if err.is_empty() { line } else { format!("Estimate unavailable: {err}{}", if let Some(rest) = line.strip_prefix("Ready to order · ") { format!(" · Parts: {rest}") } else if line.is_empty() { String::new() } else { format!(" · {line}") }) };
    let order = s(r, "order");
    if ordered(order) { format!("Ordered · {}", ordered_word(order)) } else { line }
}
/// Card.action: the button's words ("" for none)
fn buy_label(r: &Value) -> String {
    let (n, b) = (r["parts"].as_array().map_or(0, Vec::len), r["boards"].as_u64().unwrap_or(0));
    let (label, err, on) = (s(r, "label"), s(r, "error"), r["estimates"].as_bool().unwrap_or(true));
    if n + b as usize > 0 && !err.is_empty() { return "Buy it".into() }
    if n == 0 { return if b > 0 && err.is_empty() { "Buy it".into() } else { String::new() } }
    if label.is_empty() { if on { String::new() } else { "Buy it".into() } } else { format!("Buy it · {label}") }
}

/// Card.boards.j: the boards the viewer's picker offers, one path a line (from the project's folder).
fn boards_text(v: &Value) -> String { v.as_array().into_iter().flatten().filter_map(Value::as_str).filter(|p| !p.contains('\n')).collect::<Vec<_>>().join("\n") }
/// The session patch a `boards.list` answer makes (`{thread, board_list, board_default}`): the same two keys the card sets, and the multi-board systems.
pub fn keep_boards(res: &Value) -> Option<Value> {
    let th = s(res, "thread"); if th.is_empty() || !res["board_list"].is_array() { return None }
    let mut info = json!({format!("fab.boards:{th}"): boards_text(&res["board_list"]), format!("fab.board:{th}"): s(res, "board_default")});
    // an older hub of another machine says nothing of systems: nothing is known then, and nothing kept
    if let Some(all) = res["systems"].as_array() { info[format!("view.systems:{th}")] = json!(if all.is_empty() { String::new() } else { res["systems"].to_string() }); }
    Some(json!({"info": info}))
}
/// The session patch a `fab.look` answer makes: the card's fields as `fab.*` info of its thread.
pub fn keep(res: &Value) -> Option<Value> {
    let th = s(res, "thread"); if th.is_empty() || res.get("goal").is_none() { return None }
    let shown = !s(res, "intent").trim().is_empty() || res["parts"].as_array().map_or(0, Vec::len) + res["boards"].as_u64().unwrap_or(0) as usize > 0;
    let goal = s(res, "goal");
    let lead = res["lead_days"].as_u64().unwrap_or(0);
    Some(json!({"info": {
        format!("fab.line:{th}"): if goal.is_empty() { "No goal yet. Edit to say what this project is for." } else { goal },
        format!("fab.intent:{th}"): s(res, "intent"), format!("fab.buy:{th}"): buy_label(res), format!("fab.shown:{th}"): if shown { "1" } else { "" },
        format!("fab.boards:{th}"): boards_text(&res["board_files"]), format!("fab.board:{th}"): s(res, "board_default"),
        format!("fab.ready:{th}"): ready_line(res), format!("fab.again:{th}"): if ordered(s(res, "order")) { "1" } else { "" },
        format!("fab.lead:{th}"): if lead > 0 { lead.to_string() } else { String::new() },
        format!("fab.warn:{th}"): s(res, "estimate_warnings")}}))
}

/// Buy it in the thread's header (Fab.mini.tools): what the card can buy, with Ordering on, outside a buy thread. There is no bar above the composer: the person asked for it gone
/// (it showed on projects that were no KiCad project and not ready to order), and this button is there only for fab files or a KiCad project's own board (`fab.look`).
pub fn header(st: &State, thread: &str, session: &Value) -> Option<Value> {
    if st.settings.get("order.enabled").map_or(false, |v| v == "off") { return None }
    let t = st.threads.get(thread)?; if t.project.is_empty() { return None }
    let info_obj = session.get("info").and_then(Value::as_object).filter(|m| !m.is_empty())?;
    let mut kbuf = String::with_capacity(12 + thread.len());
    let info_s = |buf: &mut String, k: &str| -> &str {
        buf.clear();
        buf.push_str(k);
        buf.push(':');
        buf.push_str(thread);
        info_obj.get(buf.as_str()).and_then(Value::as_str).unwrap_or("")
    };
    let buy = info_s(&mut kbuf, "fab.buy").to_string();
    if buy.is_empty() { return None }
    kbuf.clear();
    kbuf.push_str("buy.");
    kbuf.push_str(thread);
    if st.settings.get(kbuf.as_str()).map_or(false, |v| !v.is_empty()) { return None }
    let line = info_s(&mut kbuf, "fab.ready").to_string();
    let label = if info_s(&mut kbuf, "fab.again") == "1" { "Buy again".to_string() } else { buy };
    let lead = info_s(&mut kbuf, "fab.lead").parse::<u64>().unwrap_or(0);
    let warn = info_s(&mut kbuf, "fab.warn").to_string();
    let mut tip = if line.is_empty() { "Ready to order".to_string() } else { line };
    if lead > 0 { tip.push_str(&format!(" · Est. {} {}", lead, if lead == 1 { "day" } else { "days" })); }
    if !warn.is_empty() { tip.push_str(&format!("\nWarning: {warn}")); }
    let mut b = json!({"icon": "shopping-cart", "label": label, "tip": tip, "action": "fab-buy", "value": "", "on": false, "danger": false});
    if lead > 0 { b["lead_days"] = json!(lead); }
    if !warn.is_empty() { b["estimate_warnings"] = json!(warn); }
    Some(b)
}

/// The thread a project's page buys from: the project's latest thread that is not a buy thread (an archived one only when there is no other).
pub fn page_source(st: &State, project: &str) -> Option<String> {
    st.threads.iter().filter(|(id, t)| t.project == project && !t.deleted && !id.contains('~') && st.settings.get(&format!("buy.{id}")).map_or(true, |v| v.is_empty()))
        .max_by(|a, b| (!a.1.archived, a.1.activity.max(a.1.created), a.0).cmp(&(!b.1.archived, b.1.activity.max(b.1.created), b.0))).map(|(id, _)| id.clone())
}
/// Buy it in the top row of a project's page: the header's button (`header`) for the thread the page buys from, named in `value` (the page opens that
/// thread and presses its Buy it). `card` is that thread's own `fab.look` answer. None as the header has none: nothing to order, Ordering off, no thread.
pub fn page_button(st: &State, thread: &str, card: &Value) -> Option<Value> {
    let mut b = header(st, thread, &keep(card)?)?;
    b["value"] = json!(thread); Some(b)
}

