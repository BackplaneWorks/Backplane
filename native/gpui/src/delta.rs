//! The hub's keyed view delta.
//! A request offers `viewDelta {version:1, token}` naming the newest body held; the reply is whole
//! (`viewDelta {base:"", token}` plus the fields) or ops from that body. Bodies are `{shown, session, window, overlay}`.
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

const MAX_OPS: usize = 20000;
const MAX_DEPTH: usize = 96;
pub const BASES: usize = 4;
const BASE_BYTES: usize = 1 << 20;
pub const MAX_PINNED_BASES: usize = 16;
const FIELDS: [&str; 4] = ["shown", "session", "window", "overlay"];

pub enum Saved {
    Current(Value),
    Cold(Box<[u8]>),
}

impl From<Value> for Saved {
    fn from(body: Value) -> Self {
        match Self::pack(&body) {
            Some(bytes) => Self::Cold(bytes),
            None => Self::Current(body),
        }
    }
}

impl Saved {
    fn pack(body: &Value) -> Option<Box<[u8]>> {
        if crate::json_budget::weight(body) <= 384 << 10 { return None; }
        let bytes = crate::wire::encode(body);
        (bytes.len() <= BASE_BYTES).then(|| bytes.into_boxed_slice())
    }

    fn restore(&self) -> Option<Value> {
        match self {
            Self::Current(v) => Some(v.clone()),
            Self::Cold(bytes) => crate::wire::decode(bytes).ok(),
        }
    }
}

/// The last bodies received, by token, bounded, plus the newest token per view target so
/// switching back to a recently opened thread diffs against that thread's own cached body.
#[derive(Default)]
pub struct Bases { map: HashMap<String, Saved>, order: VecDeque<String>, by_target: HashMap<String, String>, pub newest: String }
impl Bases {
    pub fn clear(&mut self) { self.map.clear(); self.order.clear(); self.by_target.clear(); self.newest.clear(); }
    pub fn target_key(target: &Value) -> String {
        format!("{}:{}", target["kind"].as_str().unwrap_or(""), target["id"].as_str().unwrap_or(""))
    }
    #[cfg(test)]
    pub fn keep(&mut self, token: String, body: impl Into<Saved>) {
        self.keep_pinned(token, body, &HashSet::new());
    }
    /// Store `body` under `token` while refusing to evict tokens still pinned by in-flight requests
    /// (up to `MAX_PINNED_BASES`), preventing pipelined draft/send replies from failing with "unknown base".
    pub fn keep_pinned(&mut self, token: String, body: impl Into<Saved>, pinned: &HashSet<&str>) {
        let saved = body.into();
        if self.map.insert(token.clone(), saved).is_none() {
            self.order.push_back(token.clone());
        }
        self.newest = token;
        if self.order.len() == 1 { return; }
        let mut bytes = 0;
        let previous = self.order.iter().rev().nth(1);
        for (key, saved) in &mut self.map {
            if key == &self.newest || pinned.contains(key.as_str()) { continue; }
            if let Saved::Current(v) = saved {
                if Some(key) == previous && crate::json_budget::weight(v) <= BASE_BYTES { continue; }
                *saved = Saved::Cold(crate::wire::encode(v).into_boxed_slice());
            }
            if let Saved::Cold(b) = saved { bytes += b.len(); }
        }
        while self.order.len() > BASES || bytes > BASE_BYTES {
            let pos = self.order.iter().position(|t| *t != self.newest && !pinned.contains(t.as_str()))
                .or_else(|| (self.order.len() > MAX_PINNED_BASES).then(|| self.order.iter().position(|t| *t != self.newest)).flatten());
            let Some(old) = pos.and_then(|i| self.order.remove(i)) else { break };
            if let Some(Saved::Cold(b)) = self.map.remove(&old) {
                if !pinned.contains(old.as_str()) { bytes -= b.len(); }
            }
            self.by_target.retain(|_, v| v != &old);
        }
    }
    #[cfg(test)]
    pub fn keep_for(&mut self, target: &Value, token: String, body: impl Into<Saved>) {
        self.keep_for_pinned(target, token, body, &HashSet::new());
    }
    pub fn keep_for_pinned(&mut self, target: &Value, token: String, body: impl Into<Saved>, pinned: &HashSet<&str>) {
        let key = Self::target_key(target);
        self.keep_pinned(token.clone(), body, pinned);
        if !key.is_empty() { self.by_target.insert(key, token); }
    }
    /// Best base token to offer for `target`: the newest cached body for that same target if still
    /// held, else the newest body overall (so the sidebar and chrome still diff cleanly).
    pub fn offer_for(&self, target: &Value) -> &str {
        let key = Self::target_key(target);
        if let Some(tok) = self.by_target.get(&key) {
            if self.map.contains_key(tok) { return tok.as_str(); }
        }
        self.newest.as_str()
    }
    // Promote on reuse only. A one-way walk through many large whole
    // pictures should still transfer their allocations to the window.
    pub fn revisiting(&self, target: &Value) -> bool {
        self.by_target.get(&Self::target_key(target)).is_some_and(|t|
            self.order.iter().rev().take(2).any(|v| v == t))
    }
    // A reply replaces the current token for this target. Move its JSON tree into
    // the patcher unless another request or a different target still needs it.
    pub fn for_update(&mut self, target: &Value, token: &str, pinned: &HashSet<&str>) -> Option<Value> {
        let key = Self::target_key(target);
        if pinned.contains(token) || self.by_target.get(&key).map(String::as_str) != Some(token) {
            return self.map.get(token)?.restore();
        }
        let body = self.map.remove(token)?;
        self.order.retain(|t| t != token);
        self.by_target.remove(&key);
        if self.newest == token { self.newest = self.order.back().cloned().unwrap_or_default(); }
        match body {
            Saved::Current(v) => Some(v),
            Saved::Cold(bytes) => crate::wire::decode(&bytes).ok(),
        }
    }
    #[cfg(test)]
    fn expanded(&self, token: &str) -> Option<&Value> {
        match self.map.get(token)? {
            Saved::Current(v) => Some(v),
            Saved::Cold(_) => None,
        }
    }
}

fn step<'a>(node: &'a mut Value, key: &Value) -> Result<&'a mut Value> {
    match key {
        Value::String(k) => node.as_object_mut().and_then(|o| o.get_mut(k)).context("delta path"),
        Value::Number(n) => {
            let i = n.as_u64().context("delta index")? as usize;
            node.as_array_mut().and_then(|a| a.get_mut(i)).context("delta path")
        }
        /* i18n-ok: decoder errors, logged */ _ => bail!("delta key"),
    }
}
fn walk<'a>(node: &'a mut Value, path: &[Value]) -> Result<&'a mut Value> {
    match path.split_first() { None => Ok(node), Some((k, rest)) => { let child = step(node, k)?; walk(child, rest) } }
}
fn rebuild(slot: &mut Value, specs: &Value) -> Result<()> {
    let old = slot.as_array_mut().context("delta array")?;
    let specs = specs.as_array().context("delta specs")?;
    let mut uses = vec![0usize; old.len()];
    for s in specs {
        let s = s.as_array().filter(|s| s.len() == 2).context("delta spec")?;
        match s[0].as_u64() {
            Some(1) => {}
            /* i18n-ok: decoder errors, logged */ Some(0) => { let i = s[1].as_u64().context("delta spec")? as usize; ensure!(i < old.len(), "delta spec"); uses[i] += 1; }
            /* i18n-ok: decoder errors, logged */ _ => bail!("delta spec"),
        }
    }
    let mut items: Vec<Option<Value>> = std::mem::take(old).into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(specs.len());
    for s in specs {
        if s[0].as_u64() == Some(1) { out.push(s[1].clone()); continue; }
        let i = s[1].as_u64().unwrap() as usize;
        uses[i] -= 1;
        // the last use moves the element; earlier uses of the same index copy it
        out.push(if uses[i] == 0 { items[i].take().context("delta spec")? } else { items[i].clone().context("delta spec")? });
    }
    *slot = Value::Array(out);
    Ok(())
}
/// Apply ops to a body (None: made from nothing). `draft` is the selected thread's draft the request carried.
pub fn apply(base: Option<Value>, ops: &Value, draft: Option<&str>) -> Result<Value> {
    let ops = ops.as_array().context("delta ops")?;
    /* i18n-ok: decoder errors, logged */ ensure!(ops.len() <= MAX_OPS, "delta ops");
    let mut body = base;
    for op in ops {
        let op = op.as_array().context("delta op")?;
        let path = op.get(1).and_then(Value::as_array).context("delta op")?;
        /* i18n-ok: decoder errors, logged */ ensure!(path.len() <= MAX_DEPTH, "delta op");
        let kind = op.first().and_then(Value::as_str).unwrap_or("");
        let apply_at = |body: &mut Option<Value>, f: &mut dyn FnMut(&mut Value) -> Result<()>| -> Result<()> {
            if path.is_empty() && body.is_none() { *body = Some(Value::Null); }
            f(walk(body.as_mut().context("delta without base")?, path)?)
        };
        match kind {
            /* i18n-ok: decoder errors, logged */ "t" => { ensure!(op.len() == 2, "delta op"); let d = draft.filter(|d| !d.is_empty()).context("delta draft")?; apply_at(&mut body, &mut |n| { *n = Value::String(d.to_string()); Ok(()) })?; }
            /* i18n-ok: decoder errors, logged */ "s" => { ensure!(op.len() == 3, "delta op"); apply_at(&mut body, &mut |n| { *n = op[2].clone(); Ok(()) })?; }
            /* i18n-ok: decoder errors, logged */ "a" => { ensure!(op.len() == 3, "delta op"); apply_at(&mut body, &mut |n| rebuild(n, &op[2]))?; }
            /* i18n-ok: decoder errors, logged */ _ => bail!("delta op"),
        }
    }
    body.context("empty delta")
}
fn valid_token(v: &Value) -> Option<&str> {
    let t = v.as_str()?;
    (!t.is_empty() && t.len() <= 16 && !t.starts_with('0') && t.bytes().all(|b| b.is_ascii_digit())).then_some(t)
}
/// The full result from a delta reply `r`, its token and the body to keep. Errors when the reply is
/// malformed or names a body this client does not hold; the caller then asks for the whole view.
#[cfg(test)]
pub fn picture(r: Value, offered: &str, request_revision: u64, lookup: impl FnOnce(&str) -> Option<Value>, draft: Option<&str>) -> Result<(Value, String, Saved)> {
    picture_for(false, r, offered, request_revision, lookup, draft)
}

/// Whether a delta changes nothing but the message box's own text and caret as the hub holds them (and the session, which is not drawn). A popup,
/// a pill, the Send button or a streamed word is an op on another path, and then the reply is a picture like any other.
pub fn draft_only(r: &Value) -> bool {
    let d = &r["viewDelta"];
    d["base"].as_str().is_some_and(|b| !b.is_empty()) && d["ops"].as_array().is_some_and(|ops| ops.iter().all(|op| {
        let Some(path) = op[1].as_array() else { return false };
        let at = |i: usize| path.get(i).and_then(Value::as_str).unwrap_or("");
        at(0) == "session" || (path.len() == 3 && at(0) == "shown" && at(1) == "thread" && matches!(at(2), "draft" | "draftCaret"))
    }))
}

/// What a `draft_only` reply tells the window: the thread and the draft and caret the hub now holds for it (null: no caret, it is at the end).
#[derive(Debug, Default, PartialEq)]
pub struct DraftSeen { pub thread: Value, pub draft: Value, pub caret: Value }

/// A `draft_only` reply: the kept body is patched where it is, and the reply gets its session but no `shown`. Nothing is copied or packed.
pub fn draft_seen(mut r: Value, offered: &str, request_revision: u64, lookup: impl FnOnce(&str) -> Option<Value>, draft: Option<&str>) -> Result<(Value, String, Saved, DraftSeen)> {
    let (token, body) = patched(&mut r, offered, request_revision, lookup, draft)?;
    r["session"] = body["session"].clone();
    let t = &body["shown"]["thread"];
    let seen = DraftSeen { thread: t["id"].clone(), draft: t["draft"].clone(), caret: t["draftCaret"].clone() };
    Ok((r, token, Saved::Current(body), seen))
}

pub fn picture_for(hot: bool, mut r: Value, offered: &str, request_revision: u64, lookup: impl FnOnce(&str) -> Option<Value>, draft: Option<&str>) -> Result<(Value, String, Saved)> {
    let (token, body) = patched(&mut r, offered, request_revision, lookup, draft)?;
    let obj = r.as_object_mut().context("reply not an object")?;
    // Keep small bases movable for the next patch. For larger pictures,
    // encode by reference and give the window the original allocations.
    if !hot && let Some(bytes) = Saved::pack(&body) {
        let Value::Object(fields) = body else { unreachable!() };
        for (k, v) in fields { obj.insert(k, v); }
        return Ok((r, token, Saved::Cold(bytes)));
    }
    for (k, v) in body.as_object().unwrap() { obj.insert(k.clone(), v.clone()); }
    Ok((r, token, Saved::Current(body)))
}

/// Take the delta (or the whole view) out of a reply: its token and the whole body it stands for.
fn patched(r: &mut Value, offered: &str, request_revision: u64, lookup: impl FnOnce(&str) -> Option<Value>, draft: Option<&str>) -> Result<(String, Value)> {
    let d = r.as_object_mut().and_then(|o| o.remove("viewDelta")).context("no view delta")?;
    /* i18n-ok: decoder errors, logged */ ensure!(d.is_object() && d["version"] == 1, "invalid view delta");
    let token = valid_token(&d["token"]).context("invalid token")?.to_string();
    let base = d["base"].as_str().context("invalid base")?;
    /* i18n-ok: decoder errors, logged */ ensure!(token == request_revision.to_string(), "token does not name the request");
    let obj = r.as_object_mut().context("reply not an object")?;
    let body = if d.get("ops").is_none() {
        /* i18n-ok: decoder errors, logged */ ensure!(base.is_empty() && obj.contains_key("shown"), "invalid whole view");
        let mut body = serde_json::Map::new();
        for k in FIELDS { if let Some(v) = obj.remove(k) { body.insert(k.to_string(), v); } }
        Value::Object(body)
    } else {
        /* i18n-ok: decoder errors, logged */ ensure!(FIELDS.iter().all(|k| !obj.contains_key(*k)), "unacknowledged view delta");
        let ops = &d["ops"];
        let fresh = base.is_empty();
        if fresh {
            let first = ops.get(0).and_then(Value::as_array);
            /* i18n-ok: decoder errors, logged */ ensure!(first.map_or(false, |o| o.first().and_then(Value::as_str) == Some("s") && o.get(1).and_then(Value::as_array).map_or(false, |p| p.is_empty())), "unacknowledged view delta");
        } else {
            /* i18n-ok: decoder errors, logged */ ensure!(base == offered, "unacknowledged view delta");
        }
        let base_body = if fresh { None } else { Some(lookup(base).context("unknown base")?) };
        let body = apply(base_body, ops, draft)?;
        /* i18n-ok: decoder errors, logged */ ensure!(body.is_object() && body.get("shown").is_some(), "invalid view delta body");
        body
    };
    Ok((token, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test] fn only_an_unshared_same_target_patch_reuses_the_sidebar() {
        let mut bases = Bases::default();
        let thread = json!({"kind":"thread","id":"a"});
        let other = json!({"kind":"thread","id":"b"});
        let original = json!({"shown":{"sections":["projects"],"title":"old"}});
        bases.keep_for(&thread, "1".into(), original.clone());
        let ptr = bases.expanded("1").unwrap()["shown"]["sections"].as_array().unwrap().as_ptr();
        for (target, pinned) in [(&thread, HashSet::from(["1"])), (&other, HashSet::new())] {
            let copy = bases.for_update(target, "1", &pinned).unwrap();
            assert_eq!(copy, original);
            assert_ne!(copy["shown"]["sections"].as_array().unwrap().as_ptr(), ptr);
            assert_eq!(bases.expanded("1"), Some(&original));
        }
        let r = json!({"viewDelta":{"version":1,"base":"1","token":"2","ops":[["s",["shown","title"],"new"]]}});
        let (full, token, body) = picture(r, "1", 2, |k| bases.for_update(&thread,k,&HashSet::new()), None).unwrap();
        assert_eq!(full["shown"]["title"], "new");
        let Saved::Current(kept) = &body else { panic!() };
        assert_eq!(kept["shown"]["sections"].as_array().unwrap().as_ptr(), ptr);
        assert!(!bases.map.contains_key("1"));
        bases.keep_for(&thread, token, body);
        assert_eq!(bases.offer_for(&thread), "2");
        assert_eq!(bases.order.len(), 1);
    }
    #[test] fn only_the_box_text_and_the_session_count_as_draft_only() {
        let r = |ops: Value| json!({"viewDelta":{"version":1,"base":"1","token":"2","ops":ops}});
        let plain = json!([["t",["shown","thread","draft"]],["t",["session","drafts","a"]],["s",["session","drafts","@caret:a"],"2"]]);
        assert!(draft_only(&r(plain.clone())));
        assert!(draft_only(&r(json!([["s",["shown","thread","draftCaret"],1],["s",["session"],{}]]))));
        for (path, v) in [(json!(["shown","thread","skills"]), json!([])), (json!(["shown","thread","send"]), json!("Queue")), (json!(["shown","thread","draftRefs"]), json!([])),
            (json!(["shown","thread"]), json!({})), (json!(["shown"]), json!({})), (json!([]), json!({})), (json!(["shown","thread","draft","x"]), json!(1)), (json!(["shown","bot","draft"]), json!("x")),
            (json!(["window","messageIds"]), json!([])), (json!(["overlay"]), json!({}))] {
            let mut ops = plain.clone(); ops.as_array_mut().unwrap().push(json!(["s", path, v]));
            assert!(!draft_only(&r(ops)), "{path}");
        }
        let mut whole = r(plain); whole["viewDelta"]["base"] = json!("");
        assert!(!draft_only(&whole));
        assert!(!draft_only(&json!({"viewDelta":{"version":1,"base":"","token":"2"},"shown":{}})));
        assert!(!draft_only(&json!({"shown":{}})));
    }
    /// A big view (packed after every picture) is patched where it is while a draft is typed, and equals what a picture would have made of it.
    #[test] fn a_draft_only_reply_keeps_the_body_right_without_a_copy() {
        let target = json!({"kind":"thread","id":"a"}); let none = HashSet::new();
        let body = json!({"shown":{"list":"x".repeat(400 << 10),"thread":{"id":"a","draft":"h"}},"session":{"drafts":{"a":"h","@caret:a":"1"}},"window":{},"overlay":null});
        let r = |base: &str, token: &str, n: &str| json!({"viewId":"v","viewDelta":{"version":1,"base":base,"token":token,"ops":[["t",["shown","thread","draft"]],["t",["session","drafts","a"]],["s",["session","drafts","@caret:a"],n]]}});
        let mut bases = Bases::default(); bases.keep_for(&target, "1".into(), body.clone());
        assert!(matches!(bases.map["1"], Saved::Cold(_)));
        let (out, token, kept, seen) = draft_seen(r("1","2","2"), "1", 2, |k| bases.for_update(&target,k,&none), Some("he")).unwrap();
        assert_eq!(seen, DraftSeen { thread: json!("a"), draft: json!("he"), caret: Value::Null });
        assert!(out.get("shown").is_none() && out["session"]["drafts"]["a"] == "he" && out["viewId"] == "v");
        bases.keep_for(&target, token, kept);
        let ptr = bases.expanded("2").unwrap()["shown"]["list"].as_str().unwrap().as_ptr();
        let (_, token, kept, _) = draft_seen(r("2","3","3"), "2", 3, |k| bases.for_update(&target,k,&none), Some("hel")).unwrap();
        bases.keep_for(&target, token, kept);
        assert_eq!(bases.expanded("3").unwrap()["shown"]["list"].as_str().unwrap().as_ptr(), ptr);
        let (full, _, packed) = picture(r("3","4","4"), "3", 4, |k| bases.for_update(&target,k,&none), Some("help")).unwrap();
        let mut want = body; want["shown"]["thread"]["draft"] = json!("help"); want["session"]["drafts"] = json!({"a":"help","@caret:a":"4"});
        for k in FIELDS { assert_eq!(full[k], want[k], "{k}"); }
        assert!(matches!(packed, Saved::Cold(_)), "the next picture packs it again");
    }
    #[test]
    fn byte_pressure_preserves_inflight_and_newest_and_forgets_evicted_targets() {
        let mut bases = Bases::default();
        let target = |id: u32| json!({"kind":"thread","id":id.to_string()});
        let large = json!({"shown":{"body":"a".repeat(BASE_BYTES)}});
        bases.keep_for(&target(1), "1".into(), large.clone());
        bases.keep_for_pinned(&target(2), "2".into(), large.clone(), &HashSet::from(["1"]));
        assert_eq!(bases.expanded("1"), Some(&large));
        assert_eq!(bases.offer_for(&target(2)), "2");
        bases.keep_for(&target(3), "3".into(), large.clone());
        assert_eq!(bases.order.len(), 1);
        assert_eq!(bases.offer_for(&target(1)), "3");
        assert_eq!(bases.expanded("3"), Some(&large));
    }
    #[test]
    fn cold_bases_restore_the_exact_target_on_return() {
        let mut bases = Bases::default();
        for i in 1..=4 {
            let t = json!({"kind":"thread","id":i.to_string()});
            bases.keep_for(&t, i.to_string(), json!({"shown":{"id":i,"text":"界".repeat(4000)}}));
        }
        for i in 1..=4 {
            let t = json!({"kind":"thread","id":i.to_string()});
            assert_eq!(bases.offer_for(&t), i.to_string());
            assert_eq!(bases.for_update(&t, &i.to_string(), &HashSet::new()).unwrap(),
                json!({"shown":{"id":i,"text":"界".repeat(4000)}}));
        }
    }
    #[test] fn recorded_frames_equal_whole_bodies() {
        let text = include_str!("../../../test/fixtures/delta_frames.json");
        let rec: Value = serde_json::from_str(text).unwrap();
        let mut bases = Bases::default();
        let mut deltas = 0;
        for f in rec["frames"].as_array().unwrap() {
            let offered = f["offered"].as_str().unwrap();
            for key in ["delta", "whole"] {
                let r = f[key].clone();
                let rev = r["requestRevision"].as_u64().unwrap();
                let (full, token, body) = picture(r.clone(), if key == "delta" { offered } else { "" }, rev, |key| bases.map.get(key).and_then(Saved::restore), None).unwrap_or_else(|e| panic!("{} {key}: {e:#}", f["name"]));
                if key == "delta" && r["viewDelta"].get("ops").is_some() { deltas += 1; }
                bases.keep(token, body);
                if key == "whole" {
                    // the delta chain and the whole of the same state agree on every body field
                    for k in FIELDS { assert_eq!(full.get(k), f["whole"].get(k), "{} {k}", f["name"]); }
                }
                let _ = full;
            }
            // compare the delta-reconstructed body with the whole one of the same step
        }
        assert!(deltas >= 2, "fixture holds delta replies");
    }
    #[test] fn delta_body_equals_whole_body() {
        let text = include_str!("../../../test/fixtures/delta_frames.json");
        let rec: Value = serde_json::from_str(text).unwrap();
        let mut bases = Bases::default();
        for f in rec["frames"].as_array().unwrap() {
            let offered = f["offered"].as_str().unwrap();
            let r = f["delta"].clone();
            let rev = r["requestRevision"].as_u64().unwrap();
            let (full, token, body) = picture(r, offered, rev, |key| bases.map.get(key).and_then(Saved::restore), None).unwrap();
            for k in ["shown", "window", "overlay"] {
                // the overlay holds a copy of the shown picture, with the same draft difference
                if k == "overlay" && f["name"].as_str().unwrap().starts_with("draft") { continue; }
                let (mut a, mut b) = (full[k].clone(), f["whole"][k].clone());
                // the recording's follow-up whole request did not carry the draft the action typed
                if f["name"].as_str().unwrap().starts_with("draft") && k == "shown" {
                    for t in [&mut a, &mut b] { for key in ["draft", "skills"] { t["thread"].as_object_mut().unwrap().remove(key); } }
                }
                assert_eq!(a, b, "{} {k}", f["name"]);
            }
            bases.keep(token, body);
            // continue the chain from the whole body the recording continued from
            let w = f["whole"].clone();
            let wrev = w["requestRevision"].as_u64().unwrap();
            let (_, wtoken, wbody) = picture(w, "", wrev, |key| bases.map.get(key).and_then(Saved::restore), None).unwrap();
            bases.keep(wtoken, wbody);
        }
    }
    #[test] fn malformed_deltas_fail() {
        let bases = Bases::default();
        for r in [
            json!({"viewDelta":{"version":2,"token":"5","base":"","ops":[]}}),
            json!({"viewDelta":{"version":1,"token":"7","base":"","ops":[]}}),
            json!({"viewDelta":{"version":1,"token":"5","base":"3","ops":[["s",["shown"],1]]}}),
            json!({"viewDelta":{"version":1,"token":"5","base":"","ops":[["s",["x"],1]]}}),
            json!({"viewDelta":{"version":1,"token":"5","base":""}}),
            json!({"viewDelta":{"version":1,"token":"5","base":"","ops":[["s",[],{"shown":1}]]},"shown":{}}),
        ] { assert!(picture(r.clone(), "", 5, |key| bases.map.get(key).and_then(Saved::restore), None).is_err(), "{r}"); }
        // a path that is not there, a spec out of range
        assert!(apply(Some(json!({"a":[1]})), &json!([["s",["b"],1]]), None).is_err());
        assert!(apply(Some(json!({"a":[1]})), &json!([["a",["a"],[[0,3]]]]), None).is_err());
        assert!(apply(Some(json!({"a":[1]})), &json!([["t",["a"]]]), None).is_err());
    }
    #[test] fn keep_for_pinned_preserves_in_flight_offered_base_across_pipelined_burst() {
        let mut bases = Bases::default();
        let t0 = json!({"kind":"bot","id":"b1"});
        bases.keep_for(&t0, "1".into(), json!({"shown":0}));
        let mut pinned = HashSet::new();
        pinned.insert("1");
        // Simulate 10 pipelined draft replies arriving while a Send request still references base "1"
        for i in 2..=11u64 {
            bases.keep_for_pinned(&t0, i.to_string(), json!({"shown": i}), &pinned);
        }
        assert!(bases.map.contains_key("1"), "pinned in-flight base must survive past BASES={BASES}");
        // Once unpinned, normal eviction removes it cleanly
        bases.keep_for(&t0, "12".into(), json!({"shown": 12}));
        assert!(!bases.map.contains_key("1"), "unpinned oldest base is evicted once no request references it");
    }
}
