//! Reading snapshots back: ranked hotspots, frame/jank and repaint attribution, lock contention, slowest traces with their nested breakdown, and
//! commit-over-commit regression diffs with noise guards. Pure functions over snapshot JSON (the files, or a live hub's `dev.profile.report`),
//! so the optimizer bot and a person get the same numbers; `text_*` renders them as tables.
use crate::hist::Hist;
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap}, path::Path};

/// Every snapshot under a dev-profile folder (all apps, rotated files included), oldest first. Lines of another schema are skipped.
pub fn load_dir(dir: &Path) -> Vec<Value> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path(); if p.extension().and_then(|x| x.to_str()) != Some("jsonl") { continue }
        let Ok(s) = std::fs::read_to_string(&p) else { continue };
        for l in s.lines() { if let Ok(v) = serde_json::from_str::<Value>(l) { if v["schema_version"] == json!(crate::SCHEMA) && v["kind"] == "bp-prof.snapshot" { out.push(v) } } }
    }
    out.sort_by_key(|v| v["ts_ms"].as_u64().unwrap_or(0)); out
}

/// Commits seen, newest (by their last snapshot) first.
pub fn commits(snaps: &[Value]) -> Vec<String> {
    let mut last: HashMap<String, u64> = HashMap::new();
    for s in snaps { let c = s["commit"].as_str().unwrap_or("unknown").to_string(); let t = s["ts_ms"].as_u64().unwrap_or(0); let e = last.entry(c).or_insert(0); if t > *e { *e = t } }
    let mut v: Vec<_> = last.into_iter().collect(); v.sort_by(|a, b| b.1.cmp(&a.1)); v.into_iter().map(|x| x.0).collect()
}

#[derive(Clone)]
pub struct Opts { pub top: usize, pub traces: usize, pub commit: Option<String>, pub app: Option<String>, pub prefix: Option<String> }
impl Default for Opts { fn default() -> Self { Opts { top: 25, traces: 8, commit: None, app: None, prefix: None } } }

struct Agg { hists: BTreeMap<(String, String), Hist>, sites: HashMap<String, (String, String)>, counters: BTreeMap<(String, String), u64>, covered_ms: HashMap<String, u64>, slow: Vec<Value>, last: HashMap<String, Value>, rss_max: u64, n: usize }
fn aggregate<'a>(snaps: impl Iterator<Item = &'a Value>) -> Agg {
    let mut a = Agg { hists: BTreeMap::new(), sites: HashMap::new(), counters: BTreeMap::new(), covered_ms: HashMap::new(), slow: vec![], last: HashMap::new(), rss_max: 0, n: 0 };
    for s in snaps {
        a.n += 1; let app = s["app"].as_str().unwrap_or("?").to_string();
        *a.covered_ms.entry(app.clone()).or_insert(0) += s["window_ms"].as_u64().unwrap_or(0);
        for sp in s["spans"].as_array().into_iter().flatten() {
            let name = sp["name"].as_str().unwrap_or("?").to_string();
            a.hists.entry((app.clone(), name.clone())).or_default().merge(&Hist::from_json(sp));
            if let Some(site) = sp["site"].as_str() { a.sites.entry(name).or_insert((site.to_string(), sp["module"].as_str().unwrap_or("").to_string())); }
        }
        for (k, v) in s["counters"].as_object().into_iter().flatten() { *a.counters.entry((app.clone(), k.clone())).or_insert(0) += v.as_u64().unwrap_or(0) }
        for (k, v) in s["counter_sites"].as_object().into_iter().flatten() { if let Some(site) = v.as_str() { a.sites.entry(k.clone()).or_insert((site.to_string(), String::new())); } }
        for t in s["slow"].as_array().into_iter().flatten() { let mut t = t.clone(); t["app"] = json!(app); t["commit"] = s["commit"].clone(); a.slow.push(t) }
        a.rss_max = a.rss_max.max(s["rss_bytes"].as_u64().unwrap_or(0));
        a.last.insert(app, s.clone());
    }
    a
}
fn ms(ns: u64) -> f64 { (ns as f64 / 1e4).round() / 100.0 }
fn r2(x: f64) -> f64 { (x * 100.0).round() / 100.0 }
pub fn category(name: &str) -> &str { name.split('.').next().unwrap_or(name) }

fn stat(app: &str, name: &str, h: &Hist, covered_ms: u64, site: Option<&(String, String)>) -> Value {
    let budget = crate::budget_ms(name);
    json!({"app": app, "name": name, "category": category(name), "wait": crate::is_wait(name), "site": site.map(|s| s.0.as_str()), "module": site.map(|s| s.1.as_str()),
        "n": h.n, "total_ms": ms(h.sum), "mean_ms": if h.n > 0 { r2(h.sum as f64 / h.n as f64 / 1e6) } else { 0.0 },
        "p50_ms": ms(h.q(0.5)), "p95_ms": ms(h.q(0.95)), "p99_ms": ms(h.q(0.99)), "max_ms": ms(h.max),
        "budget_ms": budget, "pct_budget": r2(h.q(0.95) as f64 / 1e6 / budget * 100.0), "over_budget": h.above((budget * 1e6) as u64),
        "busy_pct": if covered_ms > 0 { r2(h.sum as f64 / 1e6 / covered_ms as f64 * 100.0) } else { 0.0 },
        "rate_per_s": if covered_ms > 0 { r2(h.n as f64 * 1000.0 / covered_ms as f64) } else { 0.0 }})
}

/// A slow trace as a tree: each node with its total, self time (total minus its children) and count, plus the one-line breakdown
/// (`rpc.view.update 42.1ms = present.sidebar 12.0 + lock.wait.state 2.1 + self 28.0`).
pub fn trace_tree(t: &Value) -> Value {
    let nodes: Vec<(String, i64, u64, u64, u64)> = t["nodes"].as_array().into_iter().flatten().map(|n| (n[0].as_str().unwrap_or("?").into(), n[1].as_i64().unwrap_or(-1), n[2].as_u64().unwrap_or(0), n[3].as_u64().unwrap_or(0), n[4].as_u64().unwrap_or(1))).collect();
    let total = t["dur_ns"].as_u64().unwrap_or(0);
    fn kids(nodes: &[(String, i64, u64, u64, u64)], p: i64) -> Vec<Value> {
        let mut v: Vec<Value> = nodes.iter().enumerate().filter(|(_, n)| n.1 == p).map(|(i, n)| {
            let ch = kids(nodes, i as i64); let child: u64 = nodes.iter().filter(|m| m.1 == i as i64).map(|m| m.3).sum();
            json!({"name": n.0, "start_ms": ms(n.2), "total_ms": ms(n.3), "self_ms": ms(n.3.saturating_sub(child)), "n": n.4, "children": ch})
        }).collect();
        v.sort_by(|a, b| b["total_ms"].as_f64().unwrap_or(0.0).total_cmp(&a["total_ms"].as_f64().unwrap_or(0.0))); v
    }
    let top = kids(&nodes, -1); let child: u64 = nodes.iter().filter(|n| n.1 == -1).map(|n| n.3).sum();
    let mut parts: Vec<(String, f64)> = top.iter().map(|c| (c["name"].as_str().unwrap_or("").to_string() + &if c["n"].as_u64().unwrap_or(1) > 1 { format!(" x{}", c["n"]) } else { String::new() }, c["total_ms"].as_f64().unwrap_or(0.0))).collect();
    parts.sort_by(|a, b| b.1.total_cmp(&a.1));
    let selfms = ms(total.saturating_sub(child));
    // the parts worth reading: those of 0.1 ms or more, at most eight, the rest summed
    let shown: Vec<&(String, f64)> = parts.iter().filter(|p| p.1 >= 0.1).take(8).collect(); let rest: f64 = parts.iter().map(|p| p.1).sum::<f64>() - shown.iter().map(|p| p.1).sum::<f64>();
    let line = format!("{} {:.1}ms = {}{}self {:.1}", t["name"].as_str().unwrap_or("?"), ms(total), shown.iter().map(|(n, v)| format!("{n} {v:.1} + ")).collect::<String>(), if rest >= 0.05 { format!("{} more {rest:.1} + ", parts.len() - shown.len()) } else { String::new() }, selfms);
    let wait: u64 = nodes.iter().filter(|n| n.1 == -1 && crate::is_wait(&n.0)).map(|n| n.3).sum();
    json!({"name": t["name"], "app": t["app"], "commit": t["commit"], "at_ms": t["at_ms"], "total_ms": ms(total), "self_ms": selfms, "wait_ms": ms(wait), "work_ms": ms(total.saturating_sub(wait)), "note": t["note"], "breakdown": line, "children": top,
        "overflow": t["overflow"].as_array().into_iter().flatten().map(|o| json!({"name": o[0], "n": o[1], "total_ms": ms(o[2].as_u64().unwrap_or(0))})).collect::<Vec<_>>()})
}

/// The ranked report for one commit (the newest by default): hotspots, frames, repaints, locks, slowest traces, the dataset and memory.
pub fn report(snaps: &[Value], o: &Opts) -> Value {
    let all = commits(snaps);
    let commit = o.commit.clone().or_else(|| all.first().cloned()).unwrap_or_default();
    let sel: Vec<&Value> = snaps.iter().filter(|s| s["commit"].as_str() == Some(commit.as_str()) && o.app.as_deref().map_or(true, |a| s["app"] == a)).collect();
    let a = aggregate(sel.iter().copied());
    let cov = |app: &str| a.covered_ms.get(app).copied().unwrap_or(0);
    let scoped = |n: &str| o.prefix.as_deref().map_or(true, |p| n.starts_with(p));
    // a span that cost under 0.01 ms in all is not a hotspot: counted, not listed
    let idle = a.hists.iter().filter(|((_, n), h)| scoped(n) && h.sum < 10_000).count();
    let mut waits: Vec<Value> = a.hists.iter().filter(|((_, n), h)| scoped(n) && h.sum >= 10_000 && crate::is_wait(n)).map(|((app, n), h)| stat(app, n, h, cov(app), a.sites.get(n))).collect();
    waits.sort_by(|x, y| y["total_ms"].as_f64().unwrap_or(0.0).total_cmp(&x["total_ms"].as_f64().unwrap_or(0.0)));
    // a frame's wall time is the FRAMES header's (it holds the vsync wait); its work, frame.cpu, is what ranks
    let mut hot: Vec<Value> = a.hists.iter().filter(|((_, n), h)| scoped(n) && h.sum >= 10_000 && !crate::is_wait(n) && n != "frame").map(|((app, n), h)| stat(app, n, h, cov(app), a.sites.get(n))).collect();
    hot.sort_by(|x, y| y["total_ms"].as_f64().unwrap_or(0.0).total_cmp(&x["total_ms"].as_f64().unwrap_or(0.0)));
    let over: Vec<Value> = { let mut v: Vec<Value> = hot.iter().filter(|s| s["pct_budget"].as_f64().unwrap_or(0.0) > 100.0 && s["n"].as_u64().unwrap_or(0) >= 5 && !s["name"].as_str().unwrap_or("").starts_with("lock.hold") && s["wait"] != true).cloned().collect();
        v.sort_by(|x, y| y["pct_budget"].as_f64().unwrap_or(0.0).total_cmp(&x["pct_budget"].as_f64().unwrap_or(0.0))); v.truncate(o.top); v };
    let frames: Vec<Value> = a.hists.iter().filter(|((_, n), _)| n == "frame").map(|((app, _), h)| {
        let secs = cov(app) as f64 / 1000.0;
        json!({"app": app, "n": h.n, "fps": if secs > 0.0 { r2(h.n as f64 / secs) } else { 0.0 }, "p50_ms": ms(h.q(0.5)), "p95_ms": ms(h.q(0.95)), "p99_ms": ms(h.q(0.99)), "max_ms": ms(h.max),
            "cpu_p50_ms": a.hists.get(&(app.clone(), "frame.cpu".into())).map_or(json!(null), |c| json!(ms(c.q(0.5)))), "cpu_p95_ms": a.hists.get(&(app.clone(), "frame.cpu".into())).map_or(json!(null), |c| json!(ms(c.q(0.95)))),
            "cpu_jank_16ms": a.hists.get(&(app.clone(), "frame.cpu".into())).map_or(json!(null), |c| json!(c.above(16_600_000))),
            "jank_16ms": a.counters.get(&(app.clone(), "frame.jank16".into())).copied().unwrap_or_else(|| h.above(16_600_000)),
            "jank_50ms": a.counters.get(&(app.clone(), "frame.jank50".into())).copied().unwrap_or_else(|| h.above(50_000_000))})
    }).collect();
    // a source asking for frames on its own (no input, no hub event) more than 10 times a second is a runaway loop
    // one row per source: a named cause (`composer.blink`) and the notify() line it calls (`notify.src/screens/composer.rs:560`) count the same
    // frames, so rows sharing a site merge (the named one's name kept, the larger count); the HUD's own refresh is labelled an observer, never a runaway
    let mut by: BTreeMap<(String, String), (String, u64)> = BTreeMap::new();
    for ((app, k), n) in a.counters.iter().filter(|((_, k), _)| k.starts_with("repaint.")) {
        let site = a.sites.get(k.as_str()).map(|s| s.0.clone()); let cause = &k[8..];
        let shown = cause.strip_prefix("notify.").map_or(cause.to_string(), |s| s.to_string());
        let key = (app.clone(), site.clone().unwrap_or_else(|| format!("~{cause}")));
        let e = by.entry(key).or_insert((shown.clone(), 0));
        if !cause.starts_with("notify.") { e.0 = shown } e.1 = e.1.max(*n);
    }
    let mut repaint: Vec<Value> = by.into_iter().map(|((app, site), (cause, n))| { let per_s = r2(n as f64 * 1000.0 / cov(&app).max(1) as f64);
        let site = (!site.starts_with('~')).then_some(site); let observer = cause.starts_with("devprof.") || site.as_deref().is_some_and(|s| s.contains("devprof.rs"));
        json!({"app": app, "cause": if observer { format!("{cause} (observer: the HUD)") } else { cause.clone() }, "site": site, "n": n, "per_s": per_s, "observer": observer,
            "runaway": per_s > 10.0 && !observer && !cause.starts_with("input.") && !cause.starts_with("ws.")}) }).collect();
    repaint.sort_by(|x, y| y["per_s"].as_f64().unwrap_or(0.0).total_cmp(&x["per_s"].as_f64().unwrap_or(0.0)));
    let mut locks: BTreeMap<(String, String), (Option<Value>, Option<Value>)> = BTreeMap::new();
    for ((app, n), h) in &a.hists {
        if let Some(l) = n.strip_prefix("lock.wait.") { locks.entry((app.clone(), l.into())).or_default().0 = Some(stat(app, n, h, cov(app), None)) }
        if let Some(l) = n.strip_prefix("lock.hold.") { locks.entry((app.clone(), l.into())).or_default().1 = Some(stat(app, n, h, cov(app), None)) }
    }
    let mut locks: Vec<Value> = locks.into_iter().map(|((app, l), (w, h))| { let g = |v: &Option<Value>, k: &str| v.as_ref().map_or(json!(0), |v| v[k].clone());
        json!({"app": app, "lock": l, "n": g(&h, "n"), "wait_total_ms": g(&w, "total_ms"), "wait_p95_ms": g(&w, "p95_ms"), "wait_max_ms": g(&w, "max_ms"), "hold_total_ms": g(&h, "total_ms"), "hold_p95_ms": g(&h, "p95_ms"), "hold_max_ms": g(&h, "max_ms")}) }).collect();
    locks.sort_by(|x, y| y["wait_total_ms"].as_f64().unwrap_or(0.0).total_cmp(&x["wait_total_ms"].as_f64().unwrap_or(0.0)));
    // slowest by the work in them (a frame that waited 200 ms on vsync is not slow work): total minus their top-level waits
    let work = |t: &Value| t["dur_ns"].as_u64().unwrap_or(0).saturating_sub(t["nodes"].as_array().into_iter().flatten().filter(|n| n[1].as_i64() == Some(-1) && crate::is_wait(n[0].as_str().unwrap_or(""))).map(|n| n[3].as_u64().unwrap_or(0)).sum());
    let mut slow = a.slow.clone(); slow.sort_by(|x, y| work(y).cmp(&work(x)));
    let mut seen: HashMap<String, usize> = HashMap::new(); // at most 3 of one root, so one hot path cannot fill the list
    let traces: Vec<Value> = slow.iter().filter(|t| { let c = seen.entry(t["name"].as_str().unwrap_or("").to_string()).or_insert(0); *c += 1; *c <= 3 }).take(o.traces).map(trace_tree).collect();
    let mut by_root: BTreeMap<String, (u64, u64)> = BTreeMap::new(); for t in &a.slow { let e = by_root.entry(t["name"].as_str().unwrap_or("").into()).or_insert((0, 0)); e.0 += 1; e.1 = e.1.max(t["dur_ns"].as_u64().unwrap_or(0)) }
    let apps: Vec<Value> = a.last.iter().map(|(app, s)| json!({"app": app, "covered_s": r2(cov(app) as f64 / 1000.0), "platform": s["platform"], "scale": s["scale"], "dirty": s["dirty"], "rss_mb": r2(s["rss_bytes"].as_u64().unwrap_or(0) as f64 / 1048576.0), "gauges": s["gauges"], "last_ts_ms": s["ts_ms"]})).collect();
    hot.truncate(o.top);
    json!({"schema_version": crate::SCHEMA, "kind": "bp-prof.report", "commit": commit, "commits_seen": all, "snapshots": a.n, "apps": apps, "rss_max_mb": r2(a.rss_max as f64 / 1048576.0),
        "hotspots": hot, "waits": waits, "idle_spans": idle, "over_budget": over, "frames": frames, "repaint": repaint, "locks": locks, "slow_traces": traces,
        "slow_roots": by_root.into_iter().map(|(k, (n, m))| json!({"name": k, "n": n, "max_ms": ms(m)})).collect::<Vec<_>>()})
}

#[derive(Clone)]
pub struct DiffOpts { pub min_samples: u64, pub rel: f64, pub abs_ms: f64, pub app: Option<String>, pub top: usize }
impl Default for DiffOpts { fn default() -> Self { DiffOpts { min_samples: 30, rel: 0.10, abs_ms: 0.25, app: None, top: 40 } } }

/// The head commit (newest by default) against a base (the commit seen before it by default): per span, p50/p95/mean and their change, and a
/// verdict a bot can act on: `regressed`/`improved` only when both sides have `min_samples` and the p95 moved by more than `rel` of the base AND
/// `abs_ms`; otherwise `noise` or `insufficient`. `pass` is false when anything regressed.
pub fn diff(snaps: &[Value], base: Option<&str>, head: Option<&str>, o: &DiffOpts) -> Value {
    let all = commits(snaps);
    let head = head.map(str::to_string).or_else(|| all.first().cloned()).unwrap_or_default();
    let base = base.map(str::to_string).or_else(|| all.iter().find(|c| **c != head).cloned()).unwrap_or_default();
    let pick = |c: &str| aggregate(snaps.iter().filter(|s| s["commit"].as_str() == Some(c) && o.app.as_deref().map_or(true, |a| s["app"] == a)));
    let (b, h) = (pick(&base), pick(&head));
    let mut keys: Vec<&(String, String)> = b.hists.keys().chain(h.hists.keys()).collect(); keys.sort(); keys.dedup();
    let mut rows = vec![]; let (mut reg, mut imp, mut noise, mut thin, mut waits) = (0, 0, 0, 0, 0);
    for k in keys {
        let (hb, hh) = (b.hists.get(k), h.hists.get(k));
        let st = |x: Option<&Hist>| x.map_or(json!(null), |x| json!({"n": x.n, "p50_ms": ms(x.q(0.5)), "p95_ms": ms(x.q(0.95)), "mean_ms": r2(x.sum as f64 / x.n.max(1) as f64 / 1e6), "max_ms": ms(x.max)}));
        let verdict; let (mut d95, mut d50, mut dmean, mut pct) = (0.0, 0.0, 0.0, 0.0);
        match (hb, hh) {
            (Some(x), Some(y)) => {
                d95 = r2((y.q(0.95) as f64 - x.q(0.95) as f64) / 1e6); d50 = r2((y.q(0.5) as f64 - x.q(0.5) as f64) / 1e6);
                dmean = r2((y.sum as f64 / y.n.max(1) as f64 - x.sum as f64 / x.n.max(1) as f64) / 1e6);
                let base95 = x.q(0.95) as f64 / 1e6; pct = if base95 > 0.0 { r2(d95 / base95 * 100.0) } else { 0.0 };
                // a wait (vsync/present, the hub, a queue) moves with the machine and the other side: shown, never a regression
                verdict = if crate::is_wait(&k.1) { waits += 1; "wait" }
                    else if x.n < o.min_samples || y.n < o.min_samples { thin += 1; "insufficient" }
                    else if d95.abs() < o.abs_ms || d95.abs() < base95 * o.rel { noise += 1; "noise" }
                    else if d95 > 0.0 { reg += 1; "regressed" } else { imp += 1; "improved" };
            }
            (None, Some(_)) => verdict = "new",
            (Some(_), None) => verdict = "gone",
            (None, None) => continue,
        }
        rows.push(json!({"app": k.0, "name": k.1, "category": category(&k.1), "verdict": verdict, "wait": crate::is_wait(&k.1), "site": h.sites.get(&k.1).or(b.sites.get(&k.1)).map(|s| s.0.clone()), "base": st(hb), "head": st(hh), "delta_p95_ms": d95, "delta_p50_ms": d50, "delta_mean_ms": dmean, "delta_p95_pct": pct}));
    }
    let rank = |v: &Value| match v["verdict"].as_str() { Some("regressed") => 0, Some("improved") => 1, Some("noise") => 2, Some("new") | Some("gone") => 3, Some("insufficient") => 4, _ => 5 };
    rows.sort_by(|x, y| rank(x).cmp(&rank(y)).then(y["delta_p95_ms"].as_f64().unwrap_or(0.0).abs().total_cmp(&x["delta_p95_ms"].as_f64().unwrap_or(0.0).abs())));
    rows.truncate(o.top);
    json!({"schema_version": crate::SCHEMA, "kind": "bp-prof.diff", "base": base, "head": head, "base_snapshots": b.n, "head_snapshots": h.n,
        "thresholds": {"min_samples": o.min_samples, "rel": o.rel, "abs_ms": o.abs_ms},
        "summary": {"regressed": reg, "improved": imp, "noise": noise, "insufficient": thin, "wait": waits}, "pass": reg == 0 && b.n > 0 && h.n > 0, "rows": rows})
}

// ------------------------------------------------------------------------------------------------ text

fn f(v: &Value) -> String { if let Some(n) = v.as_u64() { return n.to_string() } match v.as_f64() { Some(x) if x >= 100.0 => format!("{x:.0}"), Some(x) => format!("{x:.2}"), None => v.as_u64().map_or("-".into(), |n| n.to_string()) } }
fn trunc(s: &str, n: usize) -> String { if s.chars().count() <= n { s.to_string() } else { let mut t: String = s.chars().take(n - 1).collect(); t.push('…'); t } }

pub fn text_report(r: &Value) -> String {
    let mut o = String::new(); use std::fmt::Write;
    let _ = writeln!(o, "dev-profile report  commit {}  ({} snapshots; commits seen: {})", r["commit"].as_str().unwrap_or("?"), r["snapshots"], r["commits_seen"].as_array().map_or(0, |a| a.len()));
    for a in r["apps"].as_array().into_iter().flatten() { let _ = writeln!(o, "  {:<5} {}s profiled{}  rss {} MB  {}/{}  scale {}", a["app"].as_str().unwrap_or(""), a["covered_s"], if a["dirty"] == true { "  (dirty build)" } else { "" }, a["rss_mb"], a["platform"]["os"].as_str().unwrap_or(""), a["platform"]["arch"].as_str().unwrap_or(""), a["scale"]); }
    for fr in r["frames"].as_array().into_iter().flatten() { let _ = writeln!(o, "\nFRAMES ({})  n {}  {} fps  p50 {}  p95 {}  p99 {}  max {} ms  jank>16.6ms {}  jank>50ms {}\n  the window's own work (frame.cpu, without the present/vsync wait): p50 {}  p95 {} ms  over 16.6 ms {}", fr["app"].as_str().unwrap_or(""), fr["n"], f(&fr["fps"]), f(&fr["p50_ms"]), f(&fr["p95_ms"]), f(&fr["p99_ms"]), f(&fr["max_ms"]), fr["jank_16ms"], fr["jank_50ms"], f(&fr["cpu_p50_ms"]), f(&fr["cpu_p95_ms"]), fr["cpu_jank_16ms"]); }
    let _ = writeln!(o, "\nTOP HOTSPOTS (by total wall ms)\n  {:>3} {:<5} {:<34} {:>7} {:>9} {:>7} {:>7} {:>7} {:>7} {:>6}  {}", "#", "app", "span", "count", "total ms", "p50", "p95", "p99", "max", "%bud", "site");
    for (i, s) in r["hotspots"].as_array().into_iter().flatten().enumerate() {
        let _ = writeln!(o, "  {:>3} {:<5} {:<34} {:>7} {:>9} {:>7} {:>7} {:>7} {:>7} {:>5}%  {}", i + 1, s["app"].as_str().unwrap_or(""), trunc(s["name"].as_str().unwrap_or(""), 34), f(&s["n"]), f(&s["total_ms"]), f(&s["p50_ms"]), f(&s["p95_ms"]), f(&s["p99_ms"]), f(&s["max_ms"]), f(&s["pct_budget"]), s["site"].as_str().unwrap_or("-"));
    }
    if r["idle_spans"].as_u64().unwrap_or(0) > 0 { let _ = writeln!(o, "  (+{} spans under 0.01 ms in all, not listed)", r["idle_spans"]); }
    let wt = r["waits"].as_array().cloned().unwrap_or_default();
    if !wt.is_empty() { let _ = writeln!(o, "\nWAITS (vsync/present, the hub, queues: time spent waiting, not working)"); for s in wt.iter().take(8) { let _ = writeln!(o, "  {:<5} {:<34} {:>7} {:>9} ms  p50 {:>7}  p95 {:>7}", s["app"].as_str().unwrap_or(""), trunc(s["name"].as_str().unwrap_or(""), 34), f(&s["n"]), f(&s["total_ms"]), f(&s["p50_ms"]), f(&s["p95_ms"])); } }
    let ob = r["over_budget"].as_array().cloned().unwrap_or_default();
    if !ob.is_empty() { let _ = writeln!(o, "\nOVER BUDGET (p95 vs budget)"); for s in &ob { let _ = writeln!(o, "  {:<5} {:<34} p95 {:>7} ms / budget {} ms = {}%  ({} of {} over)", s["app"].as_str().unwrap_or(""), trunc(s["name"].as_str().unwrap_or(""), 34), f(&s["p95_ms"]), f(&s["budget_ms"]), f(&s["pct_budget"]), f(&s["over_budget"]), s["n"]); } }
    let rp = r["repaint"].as_array().cloned().unwrap_or_default();
    if !rp.is_empty() { let _ = writeln!(o, "\nREPAINT SOURCES (what asked for each frame; RUNAWAY: over 10/s on its own)"); for x in rp.iter().take(12) { let _ = writeln!(o, "  {:<5} {:<38} {:>7}  {:>7}/s  {:<32}{}", x["app"].as_str().unwrap_or(""), trunc(x["cause"].as_str().unwrap_or(""), 38), f(&x["n"]), f(&x["per_s"]), x["site"].as_str().unwrap_or("-"), if x["runaway"] == true { "  RUNAWAY" } else { "" }); } }
    let lk = r["locks"].as_array().cloned().unwrap_or_default();
    if !lk.is_empty() { let _ = writeln!(o, "\nLOCKS (wait / hold)\n  {:<5} {:<20} {:>8} {:>10} {:>8} {:>8} {:>10} {:>8} {:>8}", "app", "lock", "n", "wait tot", "p95", "max", "hold tot", "p95", "max");
        for l in lk.iter().take(12) { let _ = writeln!(o, "  {:<5} {:<20} {:>8} {:>10} {:>8} {:>8} {:>10} {:>8} {:>8}", l["app"].as_str().unwrap_or(""), trunc(l["lock"].as_str().unwrap_or(""), 20), f(&l["n"]), f(&l["wait_total_ms"]), f(&l["wait_p95_ms"]), f(&l["wait_max_ms"]), f(&l["hold_total_ms"]), f(&l["hold_p95_ms"]), f(&l["hold_max_ms"])); } }
    let tr = r["slow_traces"].as_array().cloned().unwrap_or_default();
    if !tr.is_empty() { let _ = writeln!(o, "\nSLOWEST TRACES");
        for t in &tr { let _ = writeln!(o, "  [{}] {}  (work {} ms, waiting {} ms){}", t["app"].as_str().unwrap_or(""), t["breakdown"].as_str().unwrap_or(""), f(&t["work_ms"]), f(&t["wait_ms"]), t["note"].as_str().filter(|n| !n.is_empty()).map_or(String::new(), |n| format!("   ({n})")));
            fn walk(o: &mut String, c: &[Value], d: usize) { for x in c.iter().filter(|x| x["total_ms"].as_f64().unwrap_or(0.0) >= 0.05).take(10) { let _ = writeln!(o, "    {}{:<w$} {:>8} ms  self {:>7}{}", "  ".repeat(d), trunc(x["name"].as_str().unwrap_or(""), 30), f(&x["total_ms"]), f(&x["self_ms"]), if x["n"].as_u64().unwrap_or(1) > 1 { format!("  x{}", f(&x["n"])) } else { String::new() }, w = 30 - 2 * d.min(6)); if d < 5 { walk(o, x["children"].as_array().map_or(&[][..], |v| v), d + 1) } } }
            walk(&mut o, t["children"].as_array().map_or(&[][..], |v| v), 0); } }
    o
}

pub fn text_diff(d: &Value) -> String {
    let mut o = String::new(); use std::fmt::Write;
    let s = &d["summary"];
    let _ = writeln!(o, "dev-profile diff  base {} ({} snapshots) -> head {} ({} snapshots)  {}", d["base"].as_str().unwrap_or("?"), d["base_snapshots"], d["head"].as_str().unwrap_or("?"), d["head_snapshots"], if d["pass"] == true { "PASS" } else { "FAIL" });
    let _ = writeln!(o, "  regressed {}  improved {}  noise {}  insufficient {}  waits {}   (p95 must move > {}% and > {} ms with >= {} samples a side)", s["regressed"], s["improved"], s["noise"], s["insufficient"], s["wait"], d["thresholds"]["rel"].as_f64().unwrap_or(0.0) * 100.0, d["thresholds"]["abs_ms"], d["thresholds"]["min_samples"]);
    let _ = writeln!(o, "\n  {:<12} {:<5} {:<34} {:>8} {:>8} {:>9} {:>8} {:>7} {:>7}", "verdict", "app", "span", "base p95", "head p95", "Δp95 ms", "Δ%", "n base", "n head  site");
    for r in d["rows"].as_array().into_iter().flatten() {
        let _ = writeln!(o, "  {:<12} {:<5} {:<34} {:>8} {:>8} {:>+9.2} {:>+7.1}% {:>7} {:>7}", r["verdict"].as_str().unwrap_or(""), r["app"].as_str().unwrap_or(""), trunc(r["name"].as_str().unwrap_or(""), 34), f(&r["base"]["p95_ms"]), f(&r["head"]["p95_ms"]), r["delta_p95_ms"].as_f64().unwrap_or(0.0), r["delta_p95_pct"].as_f64().unwrap_or(0.0), f(&r["base"]["n"]), f(&r["head"]["n"])); if let Some(site) = r["site"].as_str() { o.pop(); let _ = writeln!(o, "  {site}"); }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snap(commit: &str, ts: u64, name: &str, vals: &[u64]) -> Value {
        let mut h = Hist::default(); for v in vals { h.add(*v) } let mut sp = h.to_json(); sp["name"] = json!(name);
        json!({"schema_version": 1, "kind": "bp-prof.snapshot", "app": "hub", "commit": commit, "ts_ms": ts, "window_ms": 10_000, "spans": [sp], "counters": {"repaint.ws": 30}, "slow": [], "rss_bytes": 1u64 << 27})
    }
    #[test] fn report_ranks_by_total_and_flags_budget() {
        let s = vec![snap("aaa", 1, "rpc.view.update", &[30_000_000; 40]), { let mut x = snap("aaa", 2, "rpc.search", &[1_000_000; 10]); x["slow"] = json!([{"name": "rpc.view.update", "dur_ns": 42_000_000u64, "at_ms": 1, "note": "",
            "nodes": [["present.sidebar", -1, 0, 12_000_000u64, 1], ["lock.wait.state", 0, 0, 2_000_000u64, 1], ["store.get", -1, 12_000_000u64, 3_000_000u64, 40]], "overflow": []}]); x }];
        let r = report(&s, &Opts::default());
        assert_eq!(r["hotspots"][0]["name"], "rpc.view.update"); assert!(r["hotspots"][0]["pct_budget"].as_f64().unwrap() > 100.0); assert_eq!(r["over_budget"][0]["name"], "rpc.view.update");
        let t = &r["slow_traces"][0]; assert_eq!(t["self_ms"], 27.0); assert_eq!(t["children"][0]["self_ms"], 10.0);
        assert!(t["breakdown"].as_str().unwrap().starts_with("rpc.view.update 42.0ms = present.sidebar 12.0 + store.get x40 3.0 + self 27.0"), "{}", t["breakdown"]);
        assert_eq!(r["repaint"][0]["cause"], "ws"); assert!(text_report(&r).contains("TOP HOTSPOTS"));
    }
    #[test] fn diff_flags_real_regressions_and_ignores_noise_and_thin_samples() {
        let s = vec![snap("base", 1, "rpc.a", &[10_000_000; 50]), snap("base", 1, "rpc.b", &[10_000_000; 50]), snap("base", 1, "rpc.c", &[10_000_000; 5]),
            snap("head", 2, "rpc.a", &[20_000_000; 50]), snap("head", 2, "rpc.b", &[10_200_000; 50]), snap("head", 2, "rpc.c", &[90_000_000; 5])];
        let d = diff(&s, None, None, &DiffOpts::default());
        assert_eq!((d["base"].as_str(), d["head"].as_str()), (Some("base"), Some("head")));
        let v = |n: &str| d["rows"].as_array().unwrap().iter().find(|r| r["name"] == n).unwrap()["verdict"].clone();
        assert_eq!(v("rpc.a"), "regressed"); assert_eq!(v("rpc.b"), "noise"); assert_eq!(v("rpc.c"), "insufficient"); assert_eq!(d["pass"], false);
        assert!(text_diff(&d).contains("FAIL"));
    }
    #[test] fn waits_are_never_regressions_and_runaway_repaints_are_flagged() {
        let mut base = snap("a", 1, "frame.present", &[5_000_000; 50]); base["counters"] = json!({"repaint.anim.cat": 900, "repaint.notify.src/art.rs:360": 900, "repaint.input.key": 900, "repaint.devprof.hud": 900});
        base["counter_sites"] = json!({"repaint.anim.cat": "src/art.rs:360", "repaint.notify.src/art.rs:360": "src/art.rs:360"});
        let head = snap("b", 2, "frame.present", &[60_000_000; 50]);
        let d = diff(&[base.clone(), head], None, None, &DiffOpts::default());
        assert_eq!(d["rows"][0]["verdict"], "wait"); assert_eq!(d["pass"], true, "a slower vsync on another machine is not a regression");
        let r = report(&[base], &Opts { commit: Some("a".into()), ..Opts::default() });
        let cat = r["repaint"].as_array().unwrap().iter().find(|x| x["cause"] == "anim.cat").unwrap();
        assert_eq!(cat["runaway"], true); assert_eq!(cat["site"], "src/art.rs:360");
        assert_eq!(r["repaint"].as_array().unwrap().iter().filter(|x| x["site"] == "src/art.rs:360").count(), 1, "a named cause and its notify line are one row");
        let hud = r["repaint"].as_array().unwrap().iter().find(|x| x["observer"] == true).unwrap(); assert_eq!(hud["runaway"], false);
        assert_eq!(r["repaint"].as_array().unwrap().iter().find(|x| x["cause"] == "input.key").unwrap()["runaway"], false, "a person typing is no runaway");
        assert!(r["hotspots"].as_array().unwrap().iter().all(|h| h["name"] != "frame.present") && r["waits"][0]["name"] == "frame.present");
        assert!(text_report(&r).contains("RUNAWAY"));
    }
}