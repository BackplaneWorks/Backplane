//! UberOp: generalized multi-bot op log folded into settings under each bot's `uid`.
//!
//! An op is taken only as its origin's next (`n = highest seen + 1`); taken, it is kept as a line, moves the origin's count and the
//! clock, and writes its register only if it is later than the one there. A `"fired"` op keeps the highest slot a routine ran for.
//!
//! Concurrent `"mem"` edits that carry a causal parent `"ctx"` (`"<origin>.<n>"`) different from the current register's `rn` from
//! another origin are preserved as sibling conflicts under the disjoint register prefix `memx:<loser_origin>:<key>` (never colliding
//! with user memory keys containing `~` or `:`), and exposed to clients via structured [`State::memory_conflicts`] /
//! [`State::memory_conflicts_json`].
use super::json::*;
use super::State;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn key_op(u: &str, o: &str, n: u64) -> String { format!("uber.op.{u}.{o}.{n}") }
fn key_reg(u: &str, k: &str) -> String { format!("uber.r.{u}.{k}") }
fn key_stamp(u: &str, k: &str) -> String { format!("uber.rs.{u}.{k}") }
fn key_rn(u: &str, k: &str) -> String { format!("uber.rn.{u}.{k}") }

/// Structured version of a conflicted memory key (clients render machine name + timestamp + value, never raw `~origin` keys).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryConflictVersion {
    pub origin: String,
    pub at: u64,
    pub stamp: String,
    pub rn: String,
    pub value: Value,
}

/// Structured representation of a memory key with concurrent edits across machines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryConflict {
    pub key: String,
    pub conflict: bool,
    pub versions: Vec<MemoryConflictVersion>,
}

/// Ub.line: one op as a line
fn line(u: &str, o: &str, n: u64, stamp: &str, op: &str, at: u64) -> String {
    show(&json!({"u": u, "o": o, "n": n, "s": stamp, "op": op, "at": at}))
}
fn line_nop(u: &str, o: &str, n: u64, stamp: &str) -> String { line(u, o, n, stamp, "{\"k\":\"nop\"}", 0) }

/// Ub.op.key: the register an op writes ("" for fired and the unknown ones)
fn op_key(kind: &str, o: &Value) -> String {
    match kind {
        "mem" | "forget" => format!("mem:{}", gstr(o, "key", "")),
        "routine" | "routine-del" => format!("routine:{}", gstr(o, "id", "")),
        "bind" => format!("bind:{}", gstr(o, "machine", "")),
        "space" | "page" | "who" | "lease" => kind.to_string(),
        _ => String::new(),
    }
}
/// Ub.newer: whether an op beats what its register holds (later stamp; the lease by term first). An empty old stamp is always beaten.
fn newer(key: &str, nop: &str, nst: &str, oop: &str, ost: &str) -> bool {
    if ost.is_empty() { return true }
    if key == "lease" {
        let (nt, ot) = (unat(&parse_or_null(nop), "term"), unat(&parse_or_null(oop), "term"));
        return if nt != ot { nt > ot } else { nst > ost };
    }
    nst > ost
}
/// Ub.origins.add: sorted, empty entries dropped, the new one added (deduplicated)
fn list_add(cur: &str, item: &str) -> String {
    let mut v: Vec<&str> = std::iter::once(item).chain(cur.split(' ').filter(|x| !x.is_empty())).collect();
    v.sort();
    v.dedup();
    v.join(" ")
}

fn origin_of_rn(rn: &str) -> &str {
    rn.split_once('.').map_or("", |(o, _)| o)
}

impl State {
    /// All bot `uid`s that have folded at least one `UberOp` in this state.
    pub fn bot_uids(&self) -> Vec<String> {
        self.get("uber.uids", "")
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// Version vector (`origin -> highest_n`) for any bot `uid`.
    pub fn bot_vv(&self, uid: &str) -> BTreeMap<String, u64> {
        let mut vv = BTreeMap::new();
        for origin in self.get(&format!("uber.origins.{uid}"), "").split(' ').filter(|s| !s.is_empty()) {
            let n = num(&self.get(&format!("uber.vv.{uid}.{origin}"), "0"));
            if n > 0 {
                vv.insert(origin.to_string(), n);
            }
        }
        vv
    }

    /// Op log entries for `uid` newer than `peer_have` (`n > peer_have[origin]`), preserving unknown op kinds intact.
    pub fn bot_ops_since(&self, uid: &str, peer_have: &BTreeMap<String, u64>, limit: usize) -> Vec<Value> {
        let mut out = Vec::new();
        for (origin, max_n) in self.bot_vv(uid) {
            let start = peer_have.get(&origin).copied().unwrap_or(0).saturating_add(1);
            for n in start..=max_n {
                if out.len() >= limit {
                    return out;
                }
                let raw = self.get(&key_op(uid, &origin, n), "");
                if raw.is_empty() {
                    continue;
                }
                let v = parse_or_null(&raw);
                if !v.is_null() {
                    out.push(v);
                }
            }
        }
        out
    }

    /// Structured list of conflicted memory keys for `uid`.
    /// Reads from the disjoint `uber.r.<uid>.memx:<origin>:<key>` prefix so user memory keys containing `~`
    /// (e.g. `~/notes`, `v1~draft`) are never misread as conflict siblings.
    pub fn memory_conflicts(&self, uid: &str) -> Vec<MemoryConflict> {
        let prefix = format!("uber.r.{uid}.memx:");
        let mut siblings: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (k, v) in self.settings_prefix(&prefix) {
            let Some(rest) = k.strip_prefix(&prefix) else { continue };
            let Some((origin, base)) = rest.split_once(':') else { continue };
            if !origin.is_empty() && !base.is_empty() && !v.is_empty() {
                siblings.entry(base.to_string()).or_default().push((origin.to_string(), v.clone()));
            }
        }
        let mut out = Vec::new();
        for (base_key, mut sibs) in siblings {
            sibs.sort_by(|a, b| a.0.cmp(&b.0));
            let mut versions = Vec::new();
            let primary_reg = format!("mem:{base_key}");
            let primary_op = self.get(&key_reg(uid, &primary_reg), "");
            if !primary_op.is_empty() {
                let rn = self.get(&key_rn(uid, &primary_reg), "");
                let stamp = self.get(&key_stamp(uid, &primary_reg), "");
                let parsed = parse_or_null(&primary_op);
                let origin = origin_of_rn(&rn).to_string();
                let at = self.op_at(uid, &rn);
                versions.push(MemoryConflictVersion {
                    origin,
                    at,
                    stamp,
                    rn,
                    value: parsed["value"].clone(),
                });
            }
            for (sib_origin, sib_op) in sibs {
                let sib_reg = format!("memx:{sib_origin}:{base_key}");
                let rn = self.get(&key_rn(uid, &sib_reg), "");
                let stamp = self.get(&key_stamp(uid, &sib_reg), "");
                let parsed = parse_or_null(&sib_op);
                let at = self.op_at(uid, &rn);
                versions.push(MemoryConflictVersion {
                    origin: sib_origin,
                    at,
                    stamp,
                    rn,
                    value: parsed["value"].clone(),
                });
            }
            // Deterministic order across replica fold permutations: sort by origin then stamp.
            versions.sort_by(|a, b| a.origin.cmp(&b.origin).then_with(|| a.stamp.cmp(&b.stamp)));
            if versions.len() >= 2 {
                out.push(MemoryConflict {
                    key: base_key,
                    conflict: true,
                    versions,
                });
            }
        }
        out
    }

    /// Client-ready JSON projection of conflicted memory entries:
    /// `{key, conflict: true, versions: [{machine: {mid, name}, at, value, rn}]}` (never raw `~origin` keys).
    pub fn memory_conflicts_json(&self, uid: &str, name_of: impl Fn(&str) -> String) -> Vec<Value> {
        self.memory_conflicts(uid)
            .into_iter()
            .map(|c| {
                let versions: Vec<Value> = c
                    .versions
                    .into_iter()
                    .map(|v| {
                        let mname = name_of(&v.origin);
                        json!({
                            "machine": {"mid": v.origin, "name": mname},
                            "at": v.at,
                            "value": v.value,
                            "rn": v.rn,
                        })
                    })
                    .collect();
                json!({
                    "key": c.key,
                    "conflict": c.conflict,
                    "versions": versions,
                })
            })
            .collect()
    }

    fn op_at(&self, uid: &str, rn: &str) -> u64 {
        let Some((o, n_str)) = rn.split_once('.') else { return 0 };
        let raw = self.get(&key_op(uid, o, num(n_str)), "");
        unat(&parse_or_null(&raw), "at")
    }

    /// the op that held the register before is now a nop line (its "origin.n" must split in exactly two at '.')
    fn uber_nop(&mut self, uid: &str, rn: &str, ostamp: &str) {
        let ps: Vec<&str> = rn.split('.').collect();
        if ps.len() == 2 { let n = num(ps[1]); self.set(&key_op(uid, ps[0], n), &line_nop(uid, ps[0], n, ostamp)); }
    }

    fn clear_mem_conflicts(&mut self, uid: &str, base_key: &str) {
        let prefix = format!("uber.r.{uid}.memx:");
        let reg_prefix = format!("uber.r.{uid}.");
        let sib_regs: Vec<String> = self
            .settings
            .keys()
            .filter_map(|k| {
                let rest = k.strip_prefix(&prefix)?;
                let (_origin, base) = rest.split_once(':')?;
                (base == base_key).then(|| k.strip_prefix(&reg_prefix).unwrap().to_string())
            })
            .collect();
        for reg in sib_regs {
            let rn = self.get(&key_rn(uid, &reg), "");
            let ost = self.get(&key_stamp(uid, &reg), "");
            self.uber_nop(uid, &rn, &ost);
            self.settings.remove(&key_reg(uid, &reg));
            self.settings.remove(&key_stamp(uid, &reg));
            self.settings.remove(&key_rn(uid, &reg));
        }
    }

    fn uber_reg(&mut self, uid: &str, key: &str, stamp: &str, op: &str, origin: &str, n: u64, body: &Value) {
        let (oop, ost) = (self.get(&key_reg(uid, key), ""), self.get(&key_stamp(uid, key), ""));
        let cur_rn = self.get(&key_rn(uid, key), "");
        let kind = gstr(body, "k", "");
        let is_resolve = (kind == "mem" || kind == "forget") && body["resolve"].as_bool() == Some(true);

        // Causal conflict preservation for concurrent `mem` edits from distinct origins:
        // when `ctx` is supplied, not a resolution, and does not match the current `rn` (from another origin),
        // preserve both under the disjoint `memx:<loser_origin>:<base_key>` prefix!
        if !is_resolve && kind == "mem" {
            if let Some(base_key) = key.strip_prefix("mem:") {
                let ctx = gstr(body, "ctx", "");
                let cur_origin = origin_of_rn(&cur_rn);
                let old_is_mem = gstr(&parse_or_null(&oop), "k", "") == "mem";
                if !ctx.is_empty() && !cur_rn.is_empty() && ctx != cur_rn && !cur_origin.is_empty() && cur_origin != origin && old_is_mem {
                    if newer(key, op, stamp, &oop, &ost) {
                        // New op wins primary register; preserve old op as sibling conflict `memx:<cur_origin>:<base_key>` (do NOT nop old op).
                        let sib_key = format!("memx:{cur_origin}:{base_key}");
                        self.set(&key_reg(uid, &sib_key), &oop);
                        self.set(&key_stamp(uid, &sib_key), &ost);
                        self.set(&key_rn(uid, &sib_key), &cur_rn);
                        self.set(&key_reg(uid, key), op);
                        self.set(&key_stamp(uid, key), stamp);
                        self.set(&key_rn(uid, key), &format!("{origin}.{n}"));
                    } else {
                        // Existing op stays primary; preserve incoming op as sibling conflict `memx:<origin>:<base_key>`.
                        let sib_key = format!("memx:{origin}:{base_key}");
                        self.set(&key_reg(uid, &sib_key), op);
                        self.set(&key_stamp(uid, &sib_key), stamp);
                        self.set(&key_rn(uid, &sib_key), &format!("{origin}.{n}"));
                    }
                    return;
                }
            }
        }

        if !newer(key, op, stamp, &oop, &ost) { return }
        // Only clear sibling conflicts AFTER `newer(...)` succeeds, so an out-of-order stale `resolve: true`
        // can never wipe newer conflict siblings.
        if is_resolve {
            if let Some(base_key) = key.strip_prefix("mem:") {
                self.clear_mem_conflicts(uid, base_key);
            }
        }
        self.uber_nop(uid, &cur_rn, &ost);
        self.set(&key_reg(uid, key), op);
        self.set(&key_stamp(uid, key), stamp);
        self.set(&key_rn(uid, key), &format!("{origin}.{n}"));
    }

    fn uber_fired(&mut self, uid: &str, origin: &str, o: &Value) {
        let gid = gstr(o, "routine", "").to_string(); let slot = unat(o, "slot");
        if slot > num(&self.get(&format!("uber.fired.{uid}.{gid}"), "0")) {
            self.set(&format!("uber.fired.{uid}.{gid}"), &slot.to_string()); self.set(&format!("uber.firedby.{uid}.{gid}"), origin);
        }
    }

    pub(super) fn uberop(&mut self, uid: &str, origin: &str, n: u64, stamp: &str, op: &str, at: u64) {
        let vv = format!("uber.vv.{uid}.{origin}");
        if !(n == num(&self.get(&vv, "0")).wrapping_add(1) && !origin.is_empty()) { return }
        let body = parse_or_null(op); let kind = gstr(&body, "k", "").to_string(); let key = op_key(&kind, &body);
        let cur_op = self.get(&key_reg(uid, &key), "");
        let cur_st = self.get(&key_stamp(uid, &key), "");
        let cur_rn = self.get(&key_rn(uid, &key), "");
        let is_resolve = (kind == "mem" || kind == "forget") && body["resolve"].as_bool() == Some(true);
        let is_mem_conflict = !is_resolve
            && kind == "mem"
            && key.starts_with("mem:")
            && !gstr(&body, "ctx", "").is_empty()
            && !cur_rn.is_empty()
            && gstr(&body, "ctx", "") != cur_rn
            && origin_of_rn(&cur_rn) != origin
            && gstr(&parse_or_null(&cur_op), "k", "") == "mem";
        let keep = kind == "fired" || key.is_empty() || is_mem_conflict || newer(&key, op, stamp, &cur_op, &cur_st);
        self.set(&vv, &n.to_string());
        self.set(&key_op(uid, origin, n), &if keep { line(uid, origin, n, stamp, op, at) } else { line_nop(uid, origin, n, stamp) });
        if n == 1 {
            let k = format!("uber.origins.{uid}");
            let v = list_add(&self.get(&k, ""), origin);
            self.set(&k, &v);
            let uids = list_add(&self.get("uber.uids", ""), uid);
            self.set("uber.uids", &uids);
        }
        let hk = format!("uber.hlc.{uid}");
        if stamp > self.get(&hk, "").as_str() { self.set(&hk, stamp); }
        if kind == "fired" { self.uber_fired(uid, origin, &body); } else if !key.is_empty() { self.uber_reg(uid, &key, stamp, op, origin, n, &body); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fold(lines: &[&str]) -> State { let mut s = State::new(); for l in lines { s.apply_line(l); } s }
    fn ev(origin: &str, n: u64, stamp: &str, op: &str) -> String { ev_uid("u", origin, n, stamp, op, 5) }
    fn ev_uid(uid: &str, origin: &str, n: u64, stamp: &str, op: &str, at: u64) -> String {
        serde_json::to_string(&json!({"$":"UberOp","uid":uid,"origin":origin,"n":n,"stamp":stamp,"op":op,"at":at})).unwrap()
    }

    #[test] fn uber_op_only_as_the_origins_next() {
        // rust uber_op_only_as_the_origins_next
        let a = ev("m1", 1, "0000000001.000000.m1", r#"{"k":"space","spec":"a"}"#); let c = ev("m1", 3, "0000000003.000000.m1", r#"{"k":"space","spec":"c"}"#);
        let s = fold(&[&a, &c]);
        assert_eq!(s.settings["uber.vv.u.m1"], "1"); assert!(!s.settings.contains_key("uber.op.u.m1.3")); assert_eq!(s.seq, 2);
    }

    #[test] fn uber_later_stamp_wins_and_the_loser_becomes_a_nop() {
        // rust uber_later_stamp_wins_and_the_loser_becomes_a_nop
        let a = ev("m1", 1, "0000000009.000000.m1", r#"{"k":"space","spec":"new"}"#); let b = ev("m2", 1, "0000000002.000000.m2", r#"{"k":"space","spec":"old"}"#);
        let s = fold(&[&a, &b]);
        assert_eq!(s.settings["uber.r.u.space"], r#"{"k":"space","spec":"new"}"#);
        assert_eq!(s.settings["uber.op.u.m2.1"], r#"{"u":"u","o":"m2","n":1,"s":"0000000002.000000.m2","op":"{\"k\":\"nop\"}","at":0}"#);
        assert_eq!(s.settings["uber.origins.u"], "m1 m2");
    }

    #[test] fn multi_bot_uids_and_unknown_ops_are_tracked_and_diffed_independently() {
        let a = ev_uid("bot-alpha", "m1", 1, "0000000001.000000.m1", r#"{"k":"mem","key":"notes","value":"v1"}"#, 10);
        let b = ev_uid("bot-beta", "m2", 1, "0000000002.000000.m2", r#"{"k":"future_v2_op","x":42}"#, 20);
        let s = fold(&[&a, &b]);
        assert_eq!(s.bot_uids(), vec!["bot-alpha".to_string(), "bot-beta".to_string()]);
        assert_eq!(s.bot_vv("bot-alpha").get("m1"), Some(&1));
        assert_eq!(s.bot_vv("bot-beta").get("m2"), Some(&1));
        let delta = s.bot_ops_since("bot-beta", &BTreeMap::new(), 10);
        assert_eq!(delta.len(), 1);
        assert!(delta[0]["op"].as_str().unwrap().contains("future_v2_op"), "unknown op kinds forwarded intact");
    }

    #[test] fn concurrent_memory_edits_preserve_structured_conflicts_and_resolve_cleanly() {
        let base = ev_uid("bot-1", "m1", 1, "0000000001.000000.m1", r#"{"k":"mem","key":"pcb","value":"rev A"}"#, 100);
        // m1 edits from m1.1; concurrently m2 also edits from m1.1 (causal conflict!).
        let e1 = ev_uid("bot-1", "m1", 2, "0000000005.000000.m1", r#"{"k":"mem","key":"pcb","value":"rev B desktop","ctx":"m1.1"}"#, 200);
        let e2 = ev_uid("bot-1", "m2", 1, "0000000003.000000.m2", r#"{"k":"mem","key":"pcb","value":"rev B laptop","ctx":"m1.1"}"#, 205);
        let s = fold(&[&base, &e1, &e2]);

        let conflicts = s.memory_conflicts("bot-1");
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].key, "pcb", "conflict key must be clean base key, never ~origin");
        assert!(conflicts[0].conflict);
        assert_eq!(conflicts[0].versions.len(), 2);
        assert_eq!(conflicts[0].versions[0].origin, "m1");
        assert_eq!(conflicts[0].versions[0].value, json!("rev B desktop"));
        assert_eq!(conflicts[0].versions[1].origin, "m2");
        assert_eq!(conflicts[0].versions[1].value, json!("rev B laptop"));

        // Structured JSON projection for clients (never raw ~origin key).
        let cj = s.memory_conflicts_json("bot-1", |mid| match mid {
            "m1" => "Desktop".into(),
            "m2" => "Laptop".into(),
            other => other.into(),
        });
        assert_eq!(cj.len(), 1);
        assert_eq!(cj[0]["key"], "pcb");
        assert_eq!(cj[0]["conflict"], true);
        assert_eq!(cj[0]["versions"][0]["machine"], json!({"mid": "m1", "name": "Desktop"}));
        assert_eq!(cj[0]["versions"][1]["machine"], json!({"mid": "m2", "name": "Laptop"}));

        // Explicit resolution clears the sibling conflict cleanly.
        let res = ev_uid("bot-1", "m1", 3, "0000000009.000000.m1", r#"{"k":"mem","key":"pcb","value":"rev B merged","ctx":"m1.2","resolve":true}"#, 300);
        let s2 = fold(&[&base, &e1, &e2, &res]);
        assert!(s2.memory_conflicts("bot-1").is_empty());
        assert_eq!(parse_or_null(&s2.settings["uber.r.bot-1.mem:pcb"])["value"], json!("rev B merged"));

        // Commutativity: folding [base, e2, e1] produces the exact same primary register + conflict versions as [base, e1, e2].
        let s_rev = fold(&[&base, &e2, &e1]);
        assert_eq!(s.settings["uber.r.bot-1.mem:pcb"], s_rev.settings["uber.r.bot-1.mem:pcb"]);
        assert_eq!(s.memory_conflicts("bot-1"), s_rev.memory_conflicts("bot-1"));
    }

    #[test] fn memory_keys_containing_tilde_never_collide_with_conflicts_and_stale_resolve_never_wipes_siblings() {
        let k1 = ev_uid("bot-1", "m1", 1, "0000000001.000000.m1", r#"{"k":"mem","key":"~/notes","value":"home notes"}"#, 10);
        let k2 = ev_uid("bot-1", "m1", 2, "0000000002.000000.m1", r#"{"k":"mem","key":"v1~draft","value":"draft text"}"#, 20);
        let s = fold(&[&k1, &k2]);
        assert!(s.memory_conflicts("bot-1").is_empty(), "keys containing '~' must never be treated as conflict siblings");
        assert_eq!(parse_or_null(&s.settings["uber.r.bot-1.mem:~/notes"])["value"], json!("home notes"));
        assert_eq!(parse_or_null(&s.settings["uber.r.bot-1.mem:v1~draft"])["value"], json!("draft text"));

        // Stale out-of-order resolve: true (stamp 4 < winning stamp 5) must NOT wipe newer conflict siblings.
        let base = ev_uid("bot-1", "m1", 3, "0000000003.000000.m1", r#"{"k":"mem","key":"bom","value":"v1"}"#, 30);
        let e1 = ev_uid("bot-1", "m1", 4, "0000000008.000000.m1", r#"{"k":"mem","key":"bom","value":"v2-m1","ctx":"m1.3"}"#, 40);
        let e2 = ev_uid("bot-1", "m2", 1, "0000000006.000000.m2", r#"{"k":"mem","key":"bom","value":"v2-m2","ctx":"m1.3"}"#, 45);
        let stale_res = ev_uid("bot-1", "m3", 1, "0000000004.000000.m3", r#"{"k":"mem","key":"bom","value":"stale","resolve":true}"#, 35);
        let s2 = fold(&[&k1, &k2, &base, &e1, &e2, &stale_res]);
        assert_eq!(s2.memory_conflicts("bot-1").len(), 1, "stale resolve must not wipe newer conflict siblings");
        assert_eq!(parse_or_null(&s2.settings["uber.r.bot-1.mem:bom"])["value"], json!("v2-m1"));
        // And real '~' keys are still intact.
        assert_eq!(parse_or_null(&s2.settings["uber.r.bot-1.mem:~/notes"])["value"], json!("home notes"));
    }
}
