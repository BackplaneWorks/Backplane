//! `orders.*` of the `enterprise` RPC (see `client.rs`).
//!
//! Verbs:
//! - `orders.list` (`status?`, `q?`, `offset?`, `board?`) -> `{orders, counts, portal_url}`
//! - `orders.get` (`id`) -> OrderView + `portalUrl`, `stateLabel`, `approvalState`
//! - `orders.events` (`id`) -> `OrderEventView[]`
//! - `orders.documents` (`id`) -> `DocumentView[]`
//! - `orders.download_document` (`id`, `doc`, `file_name?`) -> `{path, bytes, type}`
//! - `orders.transition` (`id`, `state`, `note?`) -> OrderView + `waiting` (true on HTTP 202)
//! - `orders.create` (`title`, ...) -> OrderView
//! - `orders.issue` (`id`, `kind`: `"short" | "delayed"`, `note`) -> OrderView
//! - `orders.bom` (`board`) -> `BomLineView[]`
use super::client::{self, Answer};
use super::policy::{self, Capability};
use super::{read_secrets, Enterprise};
use crate::google::oauth;
use serde_json::{json, Value};
use std::sync::Arc;

const MAX_DOCUMENT_BYTES: u64 = 5 * 1024 * 1024;

pub const VALID_STATUSES: [&str; 9] = [
    "draft",
    "quote_requested",
    "pending_approval",
    "ordered",
    "in_fabrication",
    "shipped",
    "delivered",
    "on_hold",
    "cancelled",
];

pub fn state_label(state: &str) -> &'static str {
    match state {
        "draft" => "Draft",
        "quote_requested" => "Quote requested",
        "pending_approval" => "Pending approval",
        "ordered" => "Ordered",
        "in_fabrication" => "In fabrication",
        "shipped" => "Shipped",
        "delivered" => "Delivered",
        "on_hold" => "On hold",
        "cancelled" => "Cancelled",
        _ => "Unknown",
    }
}

/// Human-readable status combining the ledger `state` with `buyItStatus` when present.
/// An approved Buy it order enters `ordered` while still unpaid (`buyItStatus == "quoted"`),
/// and a refunded Buy it order maps to `cancelled` (`buyItStatus == "refunded"`).
pub fn state_label_for(state: &str, buy_it_status: Option<&str>) -> &'static str {
    match (state, buy_it_status) {
        ("ordered", Some("quoted")) => "Approved, waiting for payment",
        ("cancelled", Some("refunded")) => "Refunded",
        _ => state_label(state),
    }
}

/// Who an order is currently waiting on, so a multi-step approval never looks stuck.
pub fn waiting_for(order: &Value) -> Option<(&'static str, &'static str)> {
    let state = order["state"].as_str().unwrap_or("");
    let buy_it = order["buyItStatus"].as_str();
    let approved = order["approvedBy"].as_str().is_some_and(|s| !s.is_empty());
    let has_req = order["approvalRequestId"].as_str().is_some_and(|s| !s.is_empty());
    match (state, buy_it) {
        ("ordered", Some("quoted")) => Some(("payment", "Approved, waiting for payment")),
        ("pending_approval", _) if approved => Some(("requester", "Approved, waiting for requester to confirm")),
        ("pending_approval", _) if has_req => Some(("approver", "Waiting for an approver")),
        // nobody was asked yet: the next step is the buyer's
        ("pending_approval", _) => Some(("request", "Not sent for approval yet")),
        _ => None,
    }
}

pub fn approval_state(order: &Value) -> &'static str {
    if order["state"].as_str() == Some("pending_approval")
        || order["approvalRequired"].as_bool().unwrap_or(false)
    {
        "pending"
    } else if order["approvedBy"].as_str().is_some_and(|s| !s.is_empty()) {
        "approved"
    } else {
        "not_required"
    }
}

fn portal_base(ent: &Arc<Enterprise>) -> String {
    read_secrets(&ent.hub.cfg.home)
        .map(|s| s.url.trim_end_matches('/').to_string())
        .unwrap_or_default()
}

/// The portal's orders page; it has no address of its own for one order.
fn portal_url(base: &str) -> String { if base.is_empty() { String::new() } else { format!("{base}/#/purchasing") } }

fn enrich_order(mut order: Value, base_url: &str, waiting: Option<bool>) -> Value {
    if let Some(obj) = order.as_object_mut() {
        let st = obj.get("state").and_then(Value::as_str).unwrap_or("").to_string();
        let buy_it = obj.get("buyItStatus").and_then(Value::as_str).map(str::to_string);
        let url = portal_url(base_url);
        if !url.is_empty() {
            obj.insert("portalUrl".into(), json!(url));
        }
        obj.insert("stateLabel".into(), json!(state_label_for(&st, buy_it.as_deref())));
        let snapshot = Value::Object(obj.clone());
        obj.insert("approvalState".into(), json!(approval_state(&snapshot)));
        if let Some((who, label)) = waiting_for(&snapshot) {
            obj.insert("waitingOn".into(), json!(who));
            obj.insert("waitingLabel".into(), json!(label));
        }
        if let Some(w) = waiting {
            obj.insert("waiting".into(), json!(w));
        }
    }
    order
}

fn matches_board(order: &Value, needle: &str) -> bool {
    let n = needle.trim().to_ascii_lowercase();
    if n.is_empty() {
        return true;
    }
    let board = order["boardName"].as_str().unwrap_or("").to_ascii_lowercase();
    let title = order["title"].as_str().unwrap_or("").to_ascii_lowercase();
    if !board.is_empty() {
        board.contains(&n)
    } else {
        title.contains(&n)
    }
}

fn summarize_list(raw: Value, base_url: &str, board_filter: &str) -> Value {
    let items: Vec<Value> = raw
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| matches_board(o, board_filter))
        .map(|o| enrich_order(o.clone(), base_url, None))
        .collect();
    let mut pending_approval = 0usize;
    let mut active = 0usize;
    let mut delivered = 0usize;
    let mut cancelled = 0usize;
    for o in &items {
        match o["state"].as_str().unwrap_or("") {
            "pending_approval" => {
                pending_approval += 1;
                active += 1;
            }
            "delivered" => delivered += 1,
            "cancelled" => cancelled += 1,
            _ => active += 1,
        }
    }
    let portal_url = portal_url(base_url);
    json!({
        "orders": items,
        "counts": {
            "total": items.len(),
            "pending_approval": pending_approval,
            "active": active,
            "delivered": delivered,
            "cancelled": cancelled,
        },
        "portal_url": portal_url,
    })
}

fn safe_doc_name(raw: &str, doc_id: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '(' | ')'))
        .take(120)
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cleaned.is_empty() {
        format!("{doc_id}.bin")
    } else {
        cleaned
    }
}

fn list_path(p: &Value) -> Result<String, Answer> {
    let mut qs: Vec<String> = Vec::new();
    if let Some(st) = p["status"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if !VALID_STATUSES.contains(&st) {
            return Err(Answer::error(format!("Unknown order status {st:?}.")));
        }
        qs.push(oauth::pair("status", st));
    }
    if let Some(q) = p["q"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if q.len() > 120 || q.chars().any(char::is_control) {
            return Err(Answer::error("Search query is too long or invalid."));
        }
        qs.push(oauth::pair("q", q));
    }
    if let Some(offset) = p["offset"].as_u64().filter(|&n| n > 0) {
        if offset > u32::MAX as u64 {
            return Err(Answer::error("Offset is out of range."));
        }
        qs.push(format!("offset={offset}"));
    }
    if qs.is_empty() {
        Ok("/v1/orders".into())
    } else {
        Ok(format!("/v1/orders?{}", qs.join("&")))
    }
}

fn check_policy(ent: &Arc<Enterprise>, cap: Capability) -> Option<Answer> {
    if read_secrets(&ent.hub.cfg.home).is_none() {
        return None;
    }
    let st = policy::state_for(&ent.hub.cfg.home);
    if matches!(st, policy::PolicyState::Active(_)) {
        if let Err(denial) = st.check_capability(cap) {
            return Some(Answer::of(client::State::NotAllowed, denial.message));
        }
    }
    None
}

pub(super) async fn op(ent: &Arc<Enterprise>, verb: &str, p: &Value) -> Answer {
    match verb {
        "list" => {
            if let Some(a) = check_policy(ent, Capability::OrdersRead) { return a; }
            list(ent, p).await
        }
        "get" => {
            if let Some(a) = check_policy(ent, Capability::OrdersRead) { return a; }
            get_one(ent, p).await
        }
        "events" => {
            if let Some(a) = check_policy(ent, Capability::OrdersRead) { return a; }
            events(ent, p).await
        }
        "documents" => {
            if let Some(a) = check_policy(ent, Capability::OrdersRead) { return a; }
            documents(ent, p).await
        }
        "download_document" => {
            if let Some(a) = check_policy(ent, Capability::OrdersRead) { return a; }
            download_document(ent, p).await
        }
        "transition" => {
            let cap = if p["state"].as_str().map(str::trim) == Some("ordered") {
                Capability::OrdersApprove
            } else {
                Capability::OrdersWrite
            };
            if let Some(a) = check_policy(ent, cap) { return a; }
            transition(ent, p).await
        }
        "create" => {
            if let Some(a) = check_policy(ent, Capability::OrdersWrite) { return a; }
            create(ent, p).await
        }
        "issue" => {
            if let Some(a) = check_policy(ent, Capability::OrdersWrite) { return a; }
            issue(ent, p).await
        }
        "bom" => {
            if let Some(a) = check_policy(ent, Capability::OrdersRead) { return a; }
            bom(ent, p).await
        }
        _ => Answer::error(format!("unknown enterprise op \"orders.{verb}\"")),
    }
}

async fn list(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let path = match list_path(p) {
        Ok(v) => v,
        Err(a) => return a,
    };
    let board = p["board"].as_str().unwrap_or("").trim().to_string();
    let base = portal_base(ent);
    client::get(ent, &path)
        .await
        .map(|raw| summarize_list(raw, &base, &board))
}

async fn get_one(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let id = match client::id(p, "id") {
        Ok(v) => v,
        Err(a) => return a,
    };
    let base = portal_base(ent);
    client::item(ent, &format!("/v1/orders/{id}"))
        .await
        .map(|raw| enrich_order(raw, &base, None))
}

async fn events(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let id = match client::id(p, "id") {
        Ok(v) => v,
        Err(a) => return a,
    };
    client::item(ent, &format!("/v1/orders/{id}/events")).await
}

async fn documents(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let id = match client::id(p, "id") {
        Ok(v) => v,
        Err(a) => return a,
    };
    client::item(ent, &format!("/v1/orders/{id}/documents")).await
}

async fn download_document(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let id = match client::id(p, "id") {
        Ok(v) => v,
        Err(a) => return a,
    };
    let doc = match client::id(p, "doc") {
        Ok(v) => v,
        Err(a) => return a,
    };
    let name = safe_doc_name(p["file_name"].as_str().unwrap_or(""), doc);
    let dir = ent.hub.cfg.home.join("tmp").join("enterprise-docs").join(id);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Answer::error(format!("Could not prepare download folder: {e}"));
    }
    let dest = dir.join(name);
    client::file(ent, &format!("/v1/orders/{id}/documents/{doc}"), &dest, MAX_DOCUMENT_BYTES).await
}

async fn transition(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let id = match client::id(p, "id") {
        Ok(v) => v,
        Err(a) => return a,
    };
    let state = p["state"].as_str().unwrap_or("").trim();
    if !VALID_STATUSES.contains(&state) {
        return Answer::error(format!("Unknown order state {state:?}."));
    }
    let mut body = json!({"state": state});
    if let Some(note) = p["note"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        body["note"] = json!(note);
    }
    let base = portal_base(ent);
    let a = client::send(ent, "POST", &format!("/v1/orders/{id}/transition"), Some(&body)).await;
    let waiting = a.http == 202;
    a.map(|raw| enrich_order(raw, &base, Some(waiting)))
}

async fn create(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    const ALLOWED: [&str; 15] = [
        "title",
        "boardName",
        "quantity",
        "currency",
        "totalCents",
        "lineItems",
        "vendorName",
        "vendorDomain",
        "fabReference",
        "quoteNotes",
        "shippingAddress",
        "customerEmail",
        "paymentRequired",
        "copyDocumentsFromOrderId",
        "requestId",
    ];
    let mut body = serde_json::Map::new();
    if let Some(obj) = p.as_object() {
        for key in ALLOWED {
            if let Some(v) = obj.get(key) {
                if !v.is_null() {
                    body.insert(key.into(), v.clone());
                }
            }
        }
    }
    if body.get("title").and_then(Value::as_str).map(str::trim).unwrap_or("").is_empty() {
        return Answer::error("Order title is required.");
    }
    let base = portal_base(ent);
    client::send(ent, "POST", "/v1/orders", Some(&Value::Object(body)))
        .await
        .map(|raw| enrich_order(raw, &base, None))
}

async fn issue(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let id = match client::id(p, "id") {
        Ok(v) => v,
        Err(a) => return a,
    };
    let kind = p["kind"].as_str().unwrap_or("").trim();
    if !matches!(kind, "short" | "delayed") {
        return Answer::error("Issue kind must be \"short\" or \"delayed\".");
    }
    let note = p["note"].as_str().unwrap_or("").trim();
    if note.is_empty() {
        return Answer::error("Describe the delivery issue.");
    }
    let base = portal_base(ent);
    client::send(ent, "POST", &format!("/v1/orders/{id}/issue"), Some(&json!({"kind": kind, "note": note})))
        .await
        .map(|raw| enrich_order(raw, &base, None))
}

async fn bom(ent: &Arc<Enterprise>, p: &Value) -> Answer {
    let board = p["board"].as_str().unwrap_or("").trim();
    if board.is_empty()
        || board.len() > 200
        || board.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | '?' | '#'))
    {
        return Answer::error("Board id is missing or not valid.");
    }
    let encoded = oauth::pair("b", board);
    let key = encoded.strip_prefix("b=").unwrap_or(board);
    client::get(ent, &format!("/v1/orders/bom/{key}")).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enterprise::{write_secrets, Secrets};
    use crate::{hub::Cfg, presenter::Canned};
    use std::io::{Read, Write};

    async fn test_hub(tag: &str) -> (crate::plat::tmp::TempDir, Arc<crate::hub::Hub>) {
        let dir = crate::plat::tmp::dir(&format!("ent-orders-{tag}"));
        std::fs::write(dir.join("events.jsonl"), "").unwrap();
        std::fs::write(dir.join("token"), "tok").unwrap();
        let cfg = Cfg { home: dir.to_path_buf(), version: "0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = crate::hub::Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        (dir, hub)
    }

    fn mock_server(
        expect: usize,
        handler: impl Fn(&str, &str, &str) -> (u16, String) + Send + 'static,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..expect {
                let (mut s, _) = l.accept().unwrap();
                let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut cl = 0usize;
                let mut head_end = None;
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if head_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            head_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&raw[..pos]);
                            for line in head.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        cl = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(he) = head_end {
                        if raw.len() >= he + cl {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&raw).to_string();
                let first = text.lines().next().unwrap_or("");
                let mut parts = first.split(' ');
                let method = parts.next().unwrap_or("");
                let route = parts.next().unwrap_or("");
                seen.push(text.clone());
                let (code, body) = handler(method, route, &text);
                let resp = format!(
                    "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            }
            seen
        });
        (format!("http://127.0.0.1:{port}"), h)
    }

    #[test]
    fn list_path_validates_status_and_encodes_query() {
        assert_eq!(list_path(&json!({})).unwrap(), "/v1/orders");
        assert_eq!(
            list_path(&json!({"status": "pending_approval", "q": "rev c", "offset": 20})).unwrap(),
            "/v1/orders?status=pending_approval&q=rev%20c&offset=20"
        );
        assert!(list_path(&json!({"status": "bogus"})).is_err());
        assert!(list_path(&json!({"q": "bad\nline"})).is_err());
    }

    #[test]
    fn state_label_and_waiting_on_distinguish_buy_it_and_approval_steps() {
        let unpaid = enrich_order(
            json!({"id": "o1", "state": "ordered", "buyItStatus": "quoted", "approvedBy": "u1"}),
            "https://enterprise.example",
            None,
        );
        assert_eq!(unpaid["stateLabel"], "Approved, waiting for payment");
        assert_eq!(unpaid["waitingOn"], "payment");
        assert_eq!(unpaid["waitingLabel"], "Approved, waiting for payment");

        let paid = enrich_order(
            json!({"id": "o2", "state": "ordered", "buyItStatus": "paid", "approvedBy": "u1"}),
            "https://enterprise.example",
            None,
        );
        assert_eq!(paid["stateLabel"], "Ordered");
        assert!(paid.get("waitingOn").is_none());

        let refunded = enrich_order(
            json!({"id": "o3", "state": "cancelled", "buyItStatus": "refunded"}),
            "https://enterprise.example",
            None,
        );
        assert_eq!(refunded["stateLabel"], "Refunded");

        let waiting_requester = enrich_order(
            json!({"id": "o4", "state": "pending_approval", "approvedBy": "u-admin"}),
            "https://enterprise.example",
            None,
        );
        assert_eq!(waiting_requester["waitingOn"], "requester");
        assert_eq!(waiting_requester["waitingLabel"], "Approved, waiting for requester to confirm");

        let waiting_approver = enrich_order(
            json!({"id": "o5", "state": "pending_approval", "approvalRequestId": "req-1"}),
            "https://enterprise.example",
            None,
        );
        assert_eq!(waiting_approver["waitingOn"], "approver");

        let not_asked = enrich_order(json!({"id": "o6", "state": "pending_approval"}), "https://enterprise.example", None);
        assert_eq!((&not_asked["waitingOn"], &not_asked["waitingLabel"]), (&json!("request"), &json!("Not sent for approval yet")));
        assert_eq!(waiting_approver["waitingLabel"], "Waiting for an approver");
    }

    #[tokio::test]
    async fn orders_list_get_transition_202_and_offline_cache() {
        let (_dir, hub) = test_hub("lifecycle").await;
        let ent = Enterprise::new(&hub);

        // Signed out first
        let out = op(&ent, "list", &json!({})).await;
        assert_eq!(out.state, client::State::SignedOut);

        let oid = "0b0e4c2a-1111-4222-8333-444455556666";
        let oid2 = "1b0e4c2a-1111-4222-8333-444455556666";
        let orders_json = json!([
            {"id": oid, "orderNumber": "BP-AAA111", "title": "Main PCB", "boardName": "main", "state": "pending_approval", "approvalRequired": true, "totalCents": 12500, "currency": "USD"},
            {"id": oid2, "orderNumber": "BP-BBB222", "title": "Sensor", "boardName": "sensor", "state": "delivered", "approvedBy": "u1", "totalCents": 5000, "currency": "USD"}
        ])
        .to_string();
        let transitioned = json!({
            "id": oid,
            "orderNumber": "BP-AAA111",
            "title": "Main PCB",
            "boardName": "main",
            "state": "pending_approval",
            "approvalRequired": true,
            "approvalRequestId": "2b0e4c2a-1111-4222-8333-444455556666"
        })
        .to_string();

        let (url, server) = mock_server(3, move |m, route, _| match (m, route) {
            ("GET", "/v1/orders") => (200, orders_json.clone()),
            ("GET", r) if r == format!("/v1/orders/{oid}") => (200, transitioned.clone()),
            ("POST", r) if r == format!("/v1/orders/{oid}/transition") => (202, transitioned.clone()),
            _ => (404, "{}".into()),
        });
        write_secrets(
            &hub.cfg.home,
            &Secrets { url: url.clone(), token: "tok".into(), email: "a@example.com".into(), org_slug: "acme".into(), ..Default::default() },
        )
        .unwrap();

        // List with board filter
        let listed = op(&ent, "list", &json!({"board": "main"})).await;
        assert_eq!(listed.state, client::State::Ok);
        assert_eq!(listed.data["counts"]["total"], 1);
        assert_eq!(listed.data["counts"]["pending_approval"], 1);
        assert_eq!(listed.data["orders"][0]["portalUrl"], format!("{url}/#/purchasing"));
        assert_eq!(listed.data["orders"][0]["approvalState"], "pending");
        assert_eq!(listed.data["orders"][0]["stateLabel"], "Pending approval");

        // Get one
        let got = op(&ent, "get", &json!({"id": oid})).await;
        assert_eq!(got.state, client::State::Ok);
        assert_eq!(got.data["portalUrl"], format!("{url}/#/purchasing"));

        // Transition returning HTTP 202 sets waiting=true
        let tr = op(&ent, "transition", &json!({"id": oid, "state": "ordered"})).await;
        assert_eq!((tr.state, tr.http), (client::State::Ok, 202));
        assert_eq!(tr.data["waiting"], true);

        server.join().unwrap();

        // Server is now offline: list returns cached data with offline state
        let off = op(&ent, "list", &json!({"board": "main"})).await;
        assert_eq!(off.state, client::State::Offline);
        assert_eq!(off.data["counts"]["total"], 1);
        assert_eq!(off.fetched_at, listed.fetched_at);

        // Policy denying OrdersRead blocks even cached offline reads with not_allowed
        policy::set_for_test(&hub.cfg.home, &[Capability::OrdersRead]);
        let denied = op(&ent, "list", &json!({})).await;
        assert_eq!(denied.state, client::State::NotAllowed);
        assert!(denied.data.is_null());

        // Policy denying OrdersApprove blocks transition to ordered
        policy::set_for_test(&hub.cfg.home, &[Capability::OrdersApprove]);
        let denied_app = op(&ent, "transition", &json!({"id": oid, "state": "ordered"})).await;
        assert_eq!(denied_app.state, client::State::NotAllowed);
    }
}
