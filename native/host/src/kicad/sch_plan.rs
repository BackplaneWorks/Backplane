//! A schematic plan for `kicad_edit`'s `plan_check` and `plan_apply` ops (docs/kicad-edit.md, "Schematic capture"): functional
//! blocks, each drawn in its own whole 50-mil units (parts, wires, power symbols, labels, no-connects, PWR_FLAGs), sized, arranged on
//! the sheet in their order clear of the frame and title block, with notes and a net-colour legend; nets that leave a block become
//! global labels. The plan is resolved to the same geometry an audit reads from a saved file, so everything wrong with it is found
//! before KiCad is touched: geometry, unconnected pins, shorts, free wire ends, PWR_FLAGs missing or needless, KiCad's pin conflict
//! table, the netlist against what is expected. Then it is turned into ordinary `kicad_edit` ops.
use super::sch_audit::{self as au, label_box, on_segment, power_down, pt, text_box, Finding, Label, Model, Pin, Sym, Text, Wire, B, CHAR_W};
use super::sch_sym::{key, r4, same, Libs, LibSym, P, PIN_TYPES, U};
use super::sexpr::{self, Sx};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const BLOCK_KEYS: [&str; 6] = ["parts", "wires", "power", "labels", "nc", "flags"];
/// What a plan and each of its parts may say (references/plan-format.md); a key that is none of these is refused by name, never
/// dropped. `path` is the schematic the plan was written for; a block's `box`, a note's `text`/`at` and top-level content are the
/// older form's.
const PLAN_KEYS: &[&str] = &["paper", "title", "rev", "company", "date", "comments", "blocks", "rows", "netclasses", "notes", "legend", "path", "parts", "wires", "power", "labels", "nc", "flags"];
const BLOCK_ALL: &[&str] = &["title", "color", "parts", "wires", "power", "labels", "nc", "flags", "box"];
const PART_KEYS: &[&str] = &["ref", "lib", "value", "at", "rot", "mirror", "unit", "fp", "footprint", "mpn", "fields", "text"];
const POWER_KEYS: &[&str] = &["pin", "at", "net", "stub", "dir", "drop", "symbol"];
const LABEL_KEYS: &[&str] = &["pin", "at", "net", "stub", "dir", "global"];
const NETCLASS_KEYS: &[&str] = &["name", "color", "nets"];
const NOTE_KEYS: &[&str] = &["text", "at", "size", "bold", "color"];
/// The keys of `v` (an object) that are not in `allowed`, each as an error naming where it is and what may be there.
fn unknown(v: &Value, allowed: &[&str], what: &str, out: &mut Vec<String>) {
    for k in v.as_object().into_iter().flatten().map(|(k, _)| k).filter(|k| !allowed.contains(&k.as_str())) { out.push(format!("{what}: no key `{k}` (it takes {})", allowed.join(", "))) }
}
/// Every key of a plan that the plan format does not have: its top level, blocks, parts, power and label entries, net classes, notes.
pub fn unknown_keys(d: &Value) -> Vec<String> {
    let mut out = vec![];
    unknown(d, PLAN_KEYS, "plan", &mut out);
    let content = |b: &Value, at: &str, out: &mut Vec<String>| {
        for (i, q) in b["parts"].as_array().into_iter().flatten().enumerate() { unknown(q, PART_KEYS, &format!("{at}parts[{i}]{}", q["ref"].as_str().map(|r| format!(" ({r})")).unwrap_or_default()), out) }
        for (k, keys) in [("power", POWER_KEYS), ("labels", LABEL_KEYS)] { for e in entries(&b[k]) { unknown(&e, keys, &format!("{at}{k} {}", e["net"].as_str().or(e["pin"].as_str()).unwrap_or("entry")), out) } }
    };
    content(d, "", &mut out);
    for (i, b) in d["blocks"].as_array().into_iter().flatten().enumerate() {
        let at = b["title"].as_str().map(|t| format!("block \"{t}\"")).unwrap_or_else(|| format!("blocks[{i}]"));
        unknown(b, BLOCK_ALL, &at, &mut out); content(b, &format!("{at} "), &mut out);
    }
    for (i, n) in d["netclasses"].as_array().into_iter().flatten().enumerate() { unknown(n, NETCLASS_KEYS, &format!("netclasses[{i}]"), &mut out) }
    for (i, n) in d["notes"].as_array().into_iter().flatten().enumerate() { unknown(n, NOTE_KEYS, &format!("notes[{i}]"), &mut out) }
    out
}
/// Units between a block's content and its border (the title sits in the top pad), between blocks, and kept free along the sheet edge.
const PAD_L: i64 = 4; const PAD_R: i64 = 4; const PAD_T: i64 = 7; const PAD_B: i64 = 4;
const GAP: i64 = 4;
const EDGE: i64 = 11;
/// Text size of notes and the legend, mm.
const NOTE: f64 = 1.5;
const PAPERS: [&str; 2] = ["A4", "A3"];
pub fn paper_mm(p: &str) -> Option<P> { match p { "A4" => Some((297.0, 210.0)), "A3" => Some((420.0, 297.0)), "A2" => Some((594.0, 420.0)), "A1" => Some((841.0, 594.0)), _ => None } }
const PALETTE: [(&str, &str); 13] = [("red", "#c0392b"), ("orange", "#d35400"), ("yellow", "#b7950b"), ("green", "#1e8449"), ("teal", "#148f77"), ("blue", "#1f618d"), ("purple", "#6c3483"), ("magenta", "#a93276"), ("brown", "#6e4b2a"), ("grey", "#566573"), ("gray", "#566573"), ("black", "#1b2631"), ("white", "#ffffff")];

pub type Rgb = (f64, f64, f64);
pub fn rgb(c: &str) -> Result<Rgb, String> {
    let low = c.to_lowercase();
    let h = PALETTE.iter().find(|(n, _)| *n == low).map(|x| x.1).unwrap_or(c).trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(format!("colour {c:?}: use a name (red, orange, yellow, green, teal, blue, purple, magenta, brown, grey, black) or #rrggbb")) }
    let v = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap() as f64 / 255.0;
    Ok((v(0), v(2), v(4)))
}
fn col(c: Rgb) -> Value { let r = |v: f64| (v * 1000.0).round() / 1000.0; json!({"r": r(c.0), "g": r(c.1), "b": r(c.2), "a": 1}) }
fn nm(v: f64) -> String { ((v * 1e6).round() as i64).to_string() }
fn xy_nm(p: P) -> Value { json!({"x_nm": nm(p.0), "y_nm": nm(p.1)}) }
fn out_dir(side: &str) -> Option<(f64, f64)> { match side { "left" => Some((-1.0, 0.0)), "right" => Some((1.0, 0.0)), "top" => Some((0.0, -1.0)), "bottom" => Some((0.0, 1.0)), _ => None } }
fn spin_angle(side: &str) -> i64 { match side { "left" => 180, "top" => 90, "bottom" => 270, _ => 0 } }

fn is_pt(v: &Value) -> bool { v.as_array().is_some_and(|a| a.len() == 2 && a.iter().all(|c| c.is_number())) }
fn shift(v: &Value, dx: i64, dy: i64) -> Value { if is_pt(v) { json!([v[0].as_f64().unwrap() + dx as f64, v[1].as_f64().unwrap() + dy as f64]) } else { v.clone() } }
/// `{"U1.3": "NET"}` or `[{pin, net, ...}]` as a list of entries.
fn entries(v: &Value) -> Vec<Value> {
    match v { Value::Object(o) => o.iter().map(|(k, x)| { let mut e = json!({"pin": k}); match x { Value::Object(m) => for (a, b) in m { e[a] = b.clone() }, _ => e["net"] = x.clone() } e }).collect(),
        Value::Array(a) => a.clone(), _ => vec![] }
}
fn int(v: &Value) -> Option<i64> { v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)) }

/// A block's own items as flat plan lists, moved by (dx, dy) units; labels of nets that leave the block become global labels.
fn block_content(b: &Value, dx: i64, dy: i64, glob: &HashSet<String>) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("parts".into(), json!(b["parts"].as_array().into_iter().flatten().map(|q| { let mut q = q.clone(); if q.is_object() { q["at"] = shift(&q["at"], dx, dy) } q }).collect::<Vec<_>>()));
    out.insert("wires".into(), json!(b["wires"].as_array().into_iter().flatten().map(|w| match w.as_array() { Some(a) => json!(a.iter().map(|q| shift(q, dx, dy)).collect::<Vec<_>>()), None => w.clone() }).collect::<Vec<_>>()));
    out.insert("nc".into(), b["nc"].as_array().map_or(json!([]), |a| json!(a)));
    out.insert("flags".into(), json!(b["flags"].as_array().into_iter().flatten().map(|q| shift(q, dx, dy)).collect::<Vec<_>>()));
    for k in ["power", "labels"] {
        out.insert(k.into(), json!(entries(&b[k]).into_iter().map(|mut e| { if e.is_object() {
            if !e["at"].is_null() { e["at"] = shift(&e["at"], dx, dy) }
            if k == "labels" && e["net"].as_str().is_some_and(|n| glob.contains(n)) && e.get("global").is_none() { e["global"] = json!(true) } } e }).collect::<Vec<_>>()));
    }
    out
}
fn legend_text(nc: &Value) -> String { format!("{}:  {}", nc["name"].as_str().unwrap_or(""), nc["nets"].as_array().into_iter().flatten().map(|n| n.as_str().map(str::to_string).unwrap_or_else(|| n.to_string())).collect::<Vec<_>>().join(", ")) }

#[derive(Clone, Debug)]
pub struct It { pub name: String, pub w: i64, pub h: i64, pub plain: bool }
#[derive(Clone, Debug)]
pub struct Cell { pub name: String, pub stack: Vec<It>, pub w: i64, pub h: i64, pub plain: bool }
/// One place in a row: a block, or several stacked top to bottom.
fn cell(parts: Vec<It>) -> Cell {
    Cell { name: parts.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(" / "), w: parts.iter().map(|i| i.w).max().unwrap_or(0), h: parts.iter().map(|i| i.h).sum::<i64>() + GAP * (parts.len() as i64 - 1), plain: parts.iter().all(|i| i.plain), stack: parts }
}
/// Ways to keep blocks in their order while stacking up to four neighbours that are together at most `tall` high: every way for a
/// sheet's worth of blocks (12), and for more the greedy stacking under each height that some run of neighbours has.
pub fn groupings(items: &[It], tall: i64) -> Vec<Vec<Cell>> {
    let n = items.len(); let mut out = vec![];
    if n > 12 {
        let mut hs = BTreeSet::new();
        for a in 0..n { let mut t = 0; for b in a..(a + 4).min(n) { t += items[b].h + if b > a { GAP } else { 0 }; if t <= tall || b == a { hs.insert(t); } } }
        for lim in hs.into_iter().take(80) {
            let (mut cells, mut run): (Vec<Cell>, Vec<It>) = (vec![], vec![]);
            for it in items {
                if !run.is_empty() && run.len() < 4 && run.iter().map(|i| i.h).sum::<i64>() + GAP * run.len() as i64 + it.h <= lim { run.push(it.clone()) }
                else { if !run.is_empty() { cells.push(cell(std::mem::take(&mut run))) } run = vec![it.clone()] }
            }
            if !run.is_empty() { cells.push(cell(run)) }
            out.push(cells);
        }
        return out
    }
    fn rec(items: &[It], i: usize, tall: i64, cur: &mut Vec<Cell>, out: &mut Vec<Vec<Cell>>) {
        if i == items.len() { out.push(cur.clone()); return }
        let mut t = 0;
        for j in i..(i + 4).min(items.len()) {
            t += items[j].h + if j > i { GAP } else { 0 };
            if j > i && t > tall { break }
            cur.push(cell(items[i..=j].to_vec())); rec(items, j + 1, tall, cur, out); cur.pop();
        }
    }
    rec(items, 0, tall, &mut vec![], &mut out);
    out
}
/// The rows with each extra (notes, legend) under one of the stacks, or together in a last row: every choice.
fn with_extras(rows: &[Vec<Cell>], extras: &[It]) -> Vec<Vec<Vec<Cell>>> {
    if extras.is_empty() { return vec![rows.to_vec()] }
    let flat: Vec<(usize, usize)> = rows.iter().enumerate().flat_map(|(a, r)| (0..r.len()).map(move |b| (a, b))).collect();
    fn rec(k: usize, cur: Vec<Vec<Cell>>, tail: Vec<It>, extras: &[It], flat: &[(usize, usize)], out: &mut Vec<Vec<Vec<Cell>>>) {
        if k == extras.len() { let mut r = cur; if !tail.is_empty() { r.push(tail.into_iter().map(|e| cell(vec![e])).collect()) } out.push(r); return }
        let e = &extras[k];
        let mut t2 = tail.clone(); t2.push(e.clone()); rec(k + 1, cur.clone(), t2, extras, flat, out);
        for &(a, b) in flat { let mut nxt = cur.clone(); let mut st = nxt[a][b].stack.clone(); st.push(e.clone()); nxt[a][b] = cell(st); rec(k + 1, nxt, tail.clone(), extras, flat, out) }
    }
    let mut out = vec![]; rec(0, rows.to_vec(), vec![], extras, &flat, &mut out); out
}

pub type Place = HashMap<String, (i64, i64, i64, i64)>;
/// Cells placed in rows on a paper: (block name -> (x, y, w, h) units, problems, rows, overflow). Rows run left to right, top to bottom;
/// the cells of a row get one height (a cell above the title block ends above it); rows are widened to a common right edge when that
/// takes little.
pub fn lay_rows(cells: Option<Vec<Cell>>, rows: Option<Vec<Vec<Cell>>>, paper: &str, fill: bool) -> (Place, Vec<String>, Vec<Vec<Cell>>, i64) {
    let pm = paper_mm(paper).unwrap_or((420.0, 297.0));
    let (w_, h_) = ((pm.0 / U) as i64, (pm.1 / U) as i64);
    let (xr, yb) = (w_ - EDGE, h_ - EDGE); let tbx = ((pm.0 - 120.0) / U) as i64 - 2; let tby = ((pm.1 - 45.0) / U) as i64 - 2;
    let width = |r: &[Cell]| r.iter().map(|i| i.w).sum::<i64>() + GAP * (r.len() as i64 - 1);
    let rows = rows.unwrap_or_else(|| {
        let (mut rows, mut cur, mut y): (Vec<Vec<Cell>>, Vec<Cell>, i64) = (vec![], vec![], EDGE);
        for it in cells.unwrap_or_default() {
            let mut t = cur.clone(); t.push(it.clone()); let x1 = EDGE + width(&t);
            if !cur.is_empty() && (x1 > xr || (x1 > tbx && y + it.h > tby)) { y += cur.iter().map(|i| i.h).max().unwrap_or(0) + GAP; rows.push(std::mem::replace(&mut cur, vec![it])) } else { cur = t }
        }
        if !cur.is_empty() { rows.push(cur) }
        rows
    });
    let put = |x0: i64, target: i64, taller: f64, wider: f64| -> (Place, Vec<String>, i64) {
        let (mut place, mut problems, mut over, mut y) = (Place::new(), vec![], 0i64, EDGE);
        for r in &rows {
            let mut h = r.iter().map(|i| i.h).max().unwrap_or(0); let real: Vec<&Cell> = r.iter().filter(|i| !i.plain).collect();
            if !real.is_empty() { h += (h as f64 * taller) as i64 }
            let low = y + h > tby;
            let goal = (if !low || x0 + width(r) > tbx { target } else { target.min(tbx) }) - x0;
            let extra = goal - width(r); let mut grow: HashMap<&str, i64> = HashMap::new();
            if !real.is_empty() && 0 < extra && extra as f64 <= wider * width(r) as f64 {
                let n = real.len() as i64; for (k, i) in real.iter().enumerate() { grow.insert(&i.name, extra / n + if k as i64 == n - 1 { extra % n } else { 0 }); }
            }
            let mut x = x0;
            for c in r {
                let w = c.w + grow.get(c.name.as_str()).copied().unwrap_or(0); let floor = if x + w > tbx { tby } else { yb };
                if x + w > xr { over += x + w - xr }
                if y + c.h > floor { over += y + c.h - floor; problems.push(format!("[{}] ends {} units too low{}", c.name, y + c.h - floor, if floor == tby { " (it sits above the title block)" } else { "" })) }
                let hh = c.h.max(h.min(floor - y)); let stretch: Vec<&It> = c.stack.iter().filter(|i| !i.plain).collect(); let more = hh - c.h; let mut yy = y;
                for i in &c.stack {
                    let add = if !stretch.is_empty() && !i.plain { let n = stretch.len() as i64; more / n + if std::ptr::eq(*stretch.last().unwrap(), i) { more % n } else { 0 } } else { 0 };
                    place.insert(i.name.clone(), (x, yy, if i.plain { i.w } else { w }, i.h + add)); yy += i.h + add + GAP;
                }
                x += w + GAP;
            }
            if x - GAP > xr { problems.push(format!("the row [{}] is {} units wide; {} fit", r.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(" | "), width(r), xr - EDGE)) }
            y += h + GAP;
        }
        (place, problems, over)
    };
    let target = rows.iter().map(|r| (EDGE + width(r)).min(xr)).max().unwrap_or(EDGE);
    let (mut place, mut problems, mut over) = put(EDGE, target, 0.0, 0.3);
    let slack = (xr - target).div_euclid(2);
    if slack > 0 { let alt = put(EDGE + slack, target + slack, 0.0, 0.3); if alt.2 <= over { (place, problems, over) = alt } }
    if fill && problems.is_empty() {
        let mut best = None;
        'w: for wide in [true, false] {
            if wide && ((target - EDGE) as f64) < 0.7 * (xr - EDGE) as f64 { continue }
            for taller in [0.2, 0.15, 0.1, 0.05, 0.0] {
                let alt = if wide { put(EDGE, xr, taller, 0.45) } else { put(EDGE + slack.max(0), target + slack.max(0), taller, 0.3) };
                if alt.1.is_empty() && alt.2 == 0 { best = Some(alt); break 'w }
            }
        }
        if let Some(b) = best { (place, problems, over) = b }
    }
    (place, problems, rows, over)
}

/// A placed part's reference/value layout: (field, x, y, justification).
type Lay = Vec<(String, f64, f64, &'static str)>;

/// A plan resolved to millimetre geometry: the model an audit reads from a saved file, and what the ops need.
pub struct Plan<'l> {
    libs: &'l Libs,
    pub d: Value, pub m: Model, pub errors: Vec<String>,
    /// Each block's sheet box and the shift of its own coordinates (units), for findings in the plan's own terms.
    pub local: Vec<(B, i64, i64, String)>,
    pub legend: Vec<(B, Rgb)>, pub fit: Option<String>, pub rows: Value, pub paper: String,
    pub parts: BTreeMap<String, Vec<usize>>, pub field_ops: Vec<(usize, Lay)>, pub powers: Vec<usize>, pub flags: Vec<usize>,
    pub blocks: Vec<(B, String, Rgb)>, pub polys: Vec<Vec<P>>, pub stub_ends: Vec<(Vec<P>, String)>,
}

impl<'l> Plan<'l> {
    pub fn new(data: &Value, libs: &'l Libs, sub: bool) -> Plan<'l> {
        let mut p = Plan { libs, d: data.clone(), m: Model::default(), errors: vec![], local: vec![], legend: vec![], fit: None, rows: Value::Null, paper: String::new(),
            parts: BTreeMap::new(), field_ops: vec![], powers: vec![], flags: vec![], blocks: vec![], polys: vec![], stub_ends: vec![] };
        if !data.is_object() { p.errors.push("a plan is a JSON object".into()); return p }
        if !sub { p.errors.extend(unknown_keys(data)); p.expand_blocks() }
        p.paper = p.d["paper"].as_str().unwrap_or("A3").to_string();
        p.m.page = if sub { (5000.0, 5000.0) } else { paper_mm(&p.paper).unwrap_or((420.0, 297.0)) };
        p.m.name = "plan".into();
        p.add_parts(); p.add_wires(); p.add_power(); p.add_labels(); p.add_nc(); p.add_flags();
        if !sub { p.add_blocks() }
        p.add_junctions();
        p
    }
    fn err(&mut self, m: String) { self.errors.push(m) }

    /// The box around everything drawn, in whole units, or None when there is nothing.
    pub fn extent(&self) -> Option<(i64, i64, i64, i64)> {
        let m = &self.m;
        let bs: Vec<B> = m.symbols.iter().map(|x| x.full).chain(m.texts.iter().map(|t| t.bx)).chain(m.labels.iter().map(|l| l.bx)).collect();
        let xs: Vec<f64> = bs.iter().flat_map(|b| [b.x0, b.x1]).chain(m.wires.iter().flat_map(|w| [w.a.0, w.b.0])).chain(m.noconn.iter().map(|q| q.0)).collect();
        let ys: Vec<f64> = bs.iter().flat_map(|b| [b.y0, b.y1]).chain(m.wires.iter().flat_map(|w| [w.a.1, w.b.1])).chain(m.noconn.iter().map(|q| q.1)).collect();
        if xs.is_empty() { return None }
        let mn = |v: &[f64]| v.iter().cloned().fold(f64::MAX, f64::min); let mx = |v: &[f64]| v.iter().cloned().fold(f64::MIN, f64::max);
        Some(((mn(&xs) / U + 1e-6).floor() as i64, (mn(&ys) / U + 1e-6).floor() as i64, (mx(&xs) / U - 1e-6).ceil() as i64, (mx(&ys) / U - 1e-6).ceil() as i64))
    }
    /// A sheet point as the plan wrote it: block-local units when the blocks carry their own content.
    pub fn place_of(&self, at: P) -> Value {
        let g = |v: f64| { let r = (v * 1000.0).round() / 1000.0; if r.fract() == 0.0 { json!(r as i64) } else { json!(r) } };
        for (bx, dx, dy, title) in &self.local {
            if bx.has(at, 1e-6) { return json!({"block": title, "at": [g(at.0 / U - *dx as f64), g(at.1 / U - *dy as f64)]}) }
        }
        json!({"sheet": [g(at.0 / U), g(at.1 / U)]})
    }

    fn expand_blocks(&mut self) {
        let blocks: Vec<Value> = self.d["blocks"].as_array().cloned().unwrap_or_default();
        if !blocks.iter().any(|b| BLOCK_KEYS.iter().any(|k| !b[*k].is_null())) { return }
        if BLOCK_KEYS.iter().any(|k| self.d[*k].as_array().is_some_and(|a| !a.is_empty()) || self.d[*k].as_object().is_some_and(|o| !o.is_empty())) {
            self.err("parts, wires, power, labels, nc and flags go inside their block (blocks[i].parts ...), not at the top level".into())
        }
        let blocks: Vec<Value> = blocks.into_iter().filter(|b| b.is_object()).collect();
        let mut where_: HashMap<String, HashSet<usize>> = HashMap::new();
        for (i, b) in blocks.iter().enumerate() { for e in entries(&b["labels"]) { if let Some(n) = e["net"].as_str() { where_.entry(n.into()).or_default().insert(i); } } }
        let mut glob: HashSet<String> = where_.iter().filter(|(_, w)| w.len() > 1).map(|(n, _)| n.clone()).collect();
        // a power symbol's name is sheet-wide: a label of the same name must be a global label to be the same net
        for b in &blocks { for e in entries(&b["power"]) { if let Some(n) = e["net"].as_str() { if where_.contains_key(n) { glob.insert(n.into()); } } } }
        let (mut items, mut seen, mut bbs): (Vec<It>, HashSet<String>, Vec<(i64, i64, i64, i64)>) = (vec![], HashSet::new(), vec![]);
        for (i, b) in blocks.iter().enumerate() {
            let mut title = b["title"].as_str().unwrap_or("").trim().to_string();
            if title.is_empty() { self.err(format!("blocks[{i}] needs a title")); title = format!("block {}", i + 1) }
            if !seen.insert(title.to_lowercase()) { self.err(format!("two blocks are titled \"{title}\"")) }
            let mut sd = Value::Object(block_content(b, 0, 0, &glob)); sd["path"] = self.d["path"].clone();
            let sub = Plan::new(&sd, self.libs, true);
            let others: HashSet<&str> = blocks.iter().enumerate().filter(|(j, _)| *j != i).flat_map(|(_, o)| o["parts"].as_array().into_iter().flatten().filter_map(|q| q["ref"].as_str())).collect();
            for e in &sub.errors {
                let hint = e.split("no part ").nth(1).and_then(|s| s.split_whitespace().next()).filter(|r| others.contains(r)).map(|r| format!(" of this block ({r} is in another block: blocks connect through labels with the same net name, not wires)")).unwrap_or_default();
                self.err(format!("block \"{title}\": {e}{hint}"));
            }
            let bb = sub.extent().unwrap_or_else(|| { self.err(format!("block \"{title}\" is empty")); (0, 0, 10, 10) });
            let tw = (title.chars().count() as f64 * 2.2 * CHAR_W * 1.15 / U).ceil() as i64 + 5;
            items.push(It { name: title, w: (bb.2 - bb.0 + PAD_L + PAD_R).max(tw), h: bb.3 - bb.1 + PAD_T + PAD_B, plain: false }); bbs.push(bb);
        }
        let notes: Vec<String> = self.d["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
        let ncs: Vec<Value> = if self.d["legend"].as_bool() != Some(false) { self.d["netclasses"].as_array().into_iter().flatten().filter(|n| n.is_object()).cloned().collect() } else { vec![] };
        let mut extras = vec![];
        if !notes.is_empty() { extras.push(It { name: "notes".into(), plain: true, w: (notes.iter().map(|n| n.chars().count()).max().unwrap() as f64 * NOTE * CHAR_W / U).ceil() as i64 + 3, h: 5 + 2 * notes.len() as i64 }) }
        if !ncs.is_empty() { extras.push(It { name: "legend".into(), plain: true, w: (ncs.iter().map(|n| legend_text(n).chars().count()).max().unwrap() as f64 * NOTE * CHAR_W / U).ceil() as i64 + 8, h: 5 + 2 * ncs.len() as i64 }) }
        let mut rows: Option<Vec<Vec<Cell>>> = None;
        if let Some(rr) = self.d["rows"].as_array().cloned() {
            let all: Vec<It> = items.iter().chain(&extras).cloned().collect(); let mut used: HashSet<String> = HashSet::new(); let mut out = vec![];
            let names = items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", ");
            let mut take = |n: &Value, errs: &mut Vec<String>| -> Option<It> {
                let s = n.as_str().map(str::to_string).unwrap_or_else(|| n.to_string());
                let Some(it) = all.iter().find(|i| i.name.to_lowercase() == s.trim().to_lowercase()) else { errs.push(format!("rows: no block titled \"{s}\" (blocks: {names}; also \"notes\" and \"legend\")")); return None };
                if !used.insert(it.name.clone()) { errs.push(format!("rows: \"{s}\" is listed twice")); return None }
                Some(it.clone())
            };
            let mut errs = vec![];
            for r in &rr {
                let mut row = vec![];
                for n in r.as_array().cloned().unwrap_or_else(|| vec![r.clone()]) {
                    let got: Vec<It> = n.as_array().cloned().unwrap_or_else(|| vec![n.clone()]).iter().filter_map(|m| take(m, &mut errs)).collect();
                    if !got.is_empty() { row.push(cell(got)) }
                }
                if !row.is_empty() { out.push(row) }
            }
            self.errors.extend(errs);
            let left: Vec<It> = items.iter().filter(|i| !used.contains(&i.name)).cloned().collect();
            if !left.is_empty() { self.err(format!("rows does not place: {}", left.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", "))); out.push(left.into_iter().map(|i| cell(vec![i])).collect()) }
            let rest: Vec<Cell> = extras.iter().filter(|i| !used.contains(&i.name)).map(|i| cell(vec![i.clone()])).collect();
            if !rest.is_empty() { out.push(rest) }
            rows = Some(out);
        }
        let mut asked = self.d["paper"].as_str().unwrap_or("auto").to_string();
        if asked != "auto" && paper_mm(&asked).is_none() { self.err(format!("paper {asked:?}: use auto, A4, A3, A2, A1")); asked = "auto".into() }
        let rate = |place: &Place, used: &[Vec<Cell>]| -> i64 {
            let mut waste: i64 = items.iter().map(|i| { let p = place[&i.name]; p.2 * p.3 - i.w * i.h }).sum();
            let right = items.iter().map(|i| { let p = place[&i.name]; p.0 + p.2 }).max().unwrap_or(0);
            for r in used { let c = r.last().unwrap(); let (x, y, w, _) = place[&c.stack[0].name]; waste += (right - (x + w)) * c.stack.iter().map(|i| { let p = place[&i.name]; p.1 + p.3 - y }).max().unwrap_or(0) }
            waste
        };
        type Best = ((i64, i64), Place, Vec<String>, Vec<Vec<Cell>>, String);
        let search = |rows: &Option<Vec<Vec<Cell>>>| -> Option<Best> {
            let papers: Vec<String> = if asked == "auto" { PAPERS.iter().map(|s| s.to_string()).collect() } else { vec![asked.clone()] };
            let mut best: Option<Best> = None;
            for paper in papers {
                best = None; let top = (paper_mm(&paper).unwrap().1 / U) as i64 - 2 * EDGE;
                let base: Vec<Vec<Vec<Cell>>> = match rows { Some(r) => vec![r.clone()], None => {
                    let mut b: Vec<((i64, i64), Vec<Vec<Cell>>)> = groupings(&items, top).into_iter().map(|cells| { let (place, _, used, over) = lay_rows(Some(cells), None, &paper, false); ((over, rate(&place, &used)), used) }).collect();
                    b.sort_by(|x, y| x.0.cmp(&y.0)); b.truncate(24); b.into_iter().map(|x| x.1).collect() } };
                for rr in base {
                    for cand in with_extras(&rr, if rows.is_some() { &[] } else { &extras }) {
                        let (place, problems, used, over) = lay_rows(None, Some(cand), &paper, false);
                        let k = (over, rate(&place, &used));
                        if best.as_ref().map_or(true, |b| k < b.0) { best = Some((k, place, problems, used, paper.clone())) }
                    }
                }
                if best.as_ref().is_some_and(|b| b.2.is_empty()) { break }
            }
            best
        };
        let names = |used: &[Vec<Cell>]| json!(used.iter().map(|r| r.iter().map(|c| if c.stack.len() > 1 { json!(c.stack.iter().map(|i| i.name.clone()).collect::<Vec<_>>()) } else { json!(c.name) }).collect::<Vec<_>>()).collect::<Vec<_>>());
        let Some((_, mut place, mut problems, mut used, paper)) = search(&rows) else { self.err("nothing to lay out".into()); return };
        if problems.is_empty() { let r = lay_rows(None, Some(used.clone()), &paper, true); (place, problems, used) = (r.0, r.1, r.2) }
        self.rows = names(&used);
        if !problems.is_empty() {
            let pm = paper_mm(&paper).unwrap(); let (ww, hh) = ((pm.0 / U) as i64 - 2 * EDGE, (pm.1 / U) as i64 - 2 * EDGE);
            let mut fit = format!("the blocks do not fit on {paper}: {}. The sheet holds {ww} x {hh} units (4 between blocks); the title block takes 89 x 30 of the bottom right corner. Block sizes (w x h): {}. ",
                problems.join("; "), items.iter().chain(&extras).map(|i| format!("{} {}x{}", i.name, i.w, i.h)).collect::<Vec<_>>().join(", "));
            let own = if rows.is_some() { search(&None) } else { None };
            match own { Some(o) if o.2.is_empty() => fit += &format!("Without \"rows\" the helper's own arrangement fits on {}: remove \"rows\", or start from {}.", o.4, names(&o.3)),
                _ if rows.is_some() => fit += "The helper's own arrangement (no \"rows\") does not fit either: redraw the widest or tallest blocks more compactly (parts closer to their pins, shorter label stubs, capacitor banks beside rather than above), or name a larger paper (\"paper\": \"A2\").",
                _ => fit += "No arrangement in the listed order fits: redraw the widest or tallest blocks more compactly (parts closer to their pins, shorter label stubs, capacitor banks beside rather than above), try \"rows\" in another order (a nested list stacks blocks in one column), or name a larger paper (\"paper\": \"A2\")." }
            self.fit = Some(fit);
        }
        self.d["paper"] = json!(paper);
        let mut flat: Map<String, Value> = BLOCK_KEYS.iter().map(|k| (k.to_string(), json!([]))).collect();
        let mut out_blocks = vec![];
        for ((it, bb), b) in items.iter().zip(&bbs).zip(&blocks) {
            let (x, y, w, h) = place[&it.name];
            let mut dx = x + PAD_L + (w - PAD_L - PAD_R - (bb.2 - bb.0)).div_euclid(2) - bb.0;
            let mut dy = y + PAD_T + (h - PAD_T - PAD_B - (bb.3 - bb.1)).div_euclid(2) - bb.1;
            dx -= dx.rem_euclid(2); dy -= dy.rem_euclid(2); // even shifts: what the block put on the 100 mil grid stays on it
            for (k, v) in block_content(b, dx, dy, &glob) { flat[&k].as_array_mut().unwrap().extend(v.as_array().cloned().unwrap_or_default()) }
            out_blocks.push(json!({"title": it.name, "box": [x, y, x + w, y + h], "color": b["color"].as_str().unwrap_or("grey")}));
            self.local.push((B::new(x as f64 * U, y as f64 * U, (x + w) as f64 * U, (y + h) as f64 * U), dx, dy, it.name.clone()));
        }
        for (k, v) in flat { self.d[&k] = v }
        self.d["blocks"] = json!(out_blocks);
        let mut texts: Vec<Value> = self.d["notes"].as_array().into_iter().flatten().filter(|n| n.is_object()).cloned().collect(); let mut legend = vec![];
        if !notes.is_empty() {
            let (x, y, _, _) = place["notes"];
            texts.push(json!({"text": "DESIGN NOTES", "at": [x, y + 2], "size": 2.0, "bold": true}));
            for (k, n) in notes.iter().enumerate() { texts.push(json!({"text": n, "at": [x, y + 5 + 2 * k as i64], "size": NOTE})) }
        }
        if !ncs.is_empty() {
            let (x, y, _, _) = place["legend"];
            texts.push(json!({"text": "NET COLOURS", "at": [x, y + 2], "size": 2.0, "bold": true}));
            for (k, n) in ncs.iter().enumerate() {
                let c = n["color"].as_str().unwrap_or("grey");
                texts.push(json!({"text": legend_text(n), "at": [x + 5, y + 5 + 2 * k as i64], "color": c, "size": NOTE})); legend.push(json!({"at": [x, y + 5 + 2 * k as i64], "color": c}));
            }
        }
        self.d["notes"] = json!(texts); self.d["_legend"] = json!(legend);
    }

    /// A plan point [x, y] in whole units -> mm.
    fn upt(&mut self, v: &Value, what: &str) -> P {
        if !is_pt(v) { self.err(format!("{what}: {v} is not a point [x, y] in units")); return (0.0, 0.0) }
        let (x, y) = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());
        if (x - x.round()).abs() > 1e-6 || (y - y.round()).abs() > 1e-6 { self.err(format!("{what}: {v} must be whole units (1 unit = 1.27 mm = 50 mil); use integers")) }
        (r4(x.round() * U), r4(y.round() * U))
    }
    /// "REF.PIN" -> the placed pin.
    fn pin(&mut self, name: &Value, what: &str) -> Option<Pin> {
        let Some((r, n)) = name.as_str().and_then(|s| s.split_once('.')) else { self.err(format!("{what}: {name} is not REF.PIN")); return None };
        let Some(ix) = self.parts.get(r).cloned() else { self.err(format!("{what}: {}: no part {r} in parts", name.as_str().unwrap())); return None };
        for i in &ix { if let Some(p) = self.m.symbols[*i].pins.iter().find(|p| p.number == n) { return Some(p.clone()) } }
        let mut have: Vec<String> = ix.iter().flat_map(|i| self.m.symbols[*i].pins.iter().map(|p| p.number.clone())).collect(); have.sort_by_key(|x| (x.len(), x.clone())); have.dedup();
        let lib = self.m.symbols[ix[0]].lib.clone();
        self.err(format!("{what}: {}: {r} ({lib}) has no pin {n} (pins: {})", name.as_str().unwrap(), have.join(" "))); None
    }
    /// A wire point: [x, y] units or "REF.PIN".
    fn point(&mut self, v: &Value, what: &str) -> (P, Option<Pin>) {
        if v.is_string() { match self.pin(v, what) { Some(p) => (p.at, Some(p)), None => ((0.0, 0.0), None) } } else { (self.upt(v, what), None) }
    }

    fn add_parts(&mut self) {
        let list: Vec<Value> = self.d["parts"].as_array().cloned().unwrap_or_default();
        // the units of one multi-unit part share value, footprint, MPN and fields: giving them once is enough
        let mut shared: HashMap<String, Map<String, Value>> = HashMap::new();
        for pd in &list { if let Some(r) = pd["ref"].as_str() { for k in ["value", "fp", "footprint", "mpn", "fields", "lib"] { let v = &pd[k]; if !(v.is_null() || v == "" || v == &json!({})) { shared.entry(r.into()).or_default().entry(k.to_string()).or_insert(v.clone()); } } } }
        for (i, pd0) in list.iter().enumerate() {
            let mut pd = pd0.clone();
            if let Some(r) = pd0["ref"].as_str() { let mut m = shared.get(r).cloned().unwrap_or_default(); for (k, v) in pd0.as_object().unwrap() { if !(v.is_null() || v == "") { m.insert(k.clone(), v.clone()); } } pd = Value::Object(m) }
            let refd = pd["ref"].as_str().unwrap_or("").to_string(); let lib_id = pd["lib"].as_str().unwrap_or("").to_string();
            let Some((lib, name)) = lib_id.split_once(':').filter(|_| !refd.is_empty()) else { self.err(format!("parts[{i}]: needs ref and lib \"Library:Symbol\" ({pd0})")); continue };
            let Some(ls) = self.libs.load(lib, name) else { self.err(format!("{refd}: symbol {lib_id} not found (check the name with {{pins: \"{lib_id}\"}})")); continue };
            let mut rot = int(&pd["rot"]).unwrap_or(0);
            if ![0, 90, 180, 270].contains(&rot) { self.err(format!("{refd}: rot {rot} must be 0, 90, 180 or 270")); rot = 0 }
            // a mirror flips the library drawing first, then it is turned (KiCad's own order): the pins are placed through both
            let mirror = match &pd["mirror"] { Value::Null => "", Value::String(m) if ["", "x", "y"].contains(&m.as_str()) => m.as_str(), m => { self.err(format!("{refd}: mirror {m} must be \"x\" (top and bottom swapped) or \"y\" (left and right swapped)")); "" } }.to_string();
            let unit = int(&pd["unit"]).unwrap_or(1).max(1) as u32; let at = self.upt(&pd["at"], &format!("{refd} at"));
            let (mut body, _, pins) = au::place(Some(&ls), at, rot, &mirror, unit, 1, &refd);
            if body.x1 - body.x0 < 1.6 && (body.centre().0 - at.0).abs() < 1.0 { body = B::new(at.0 - 0.9, body.y0, at.0 + 0.9, body.y1) }
            if body.y1 - body.y0 < 1.6 && (body.centre().1 - at.1).abs() < 1.0 { body = B::new(body.x0, at.1 - 0.9, body.x1, at.1 + 0.9) }
            let mut full = body; for p in pins.iter().filter(|p| !p.hidden) { full = B::new(full.x0.min(p.at.0), full.y0.min(p.at.1), full.x1.max(p.at.0), full.y1.max(p.at.1)) }
            let value = pd["value"].as_str().map(str::to_string).unwrap_or_else(|| ls.prop("Value").map(|p| p.value.clone()).unwrap_or_else(|| name.to_string()));
            let fp = pd["fp"].as_str().or_else(|| pd["footprint"].as_str()).map(str::to_string).unwrap_or_else(|| ls.prop("Footprint").map(|p| p.value.clone()).unwrap_or_default());
            let mut fields: BTreeMap<String, String> = pd["fields"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect()).unwrap_or_default();
            if let Some(m) = pd["mpn"].as_str() { fields.insert("MPN".into(), m.into()); }
            if self.parts.get(&refd).is_some_and(|ix| ix.iter().any(|j| self.m.symbols[*j].unit == unit)) { self.err(format!("{refd}: placed twice (unit {unit})")) }
            let mut props: BTreeMap<String, String> = [("Reference".to_string(), refd.clone()), ("Value".into(), value.clone()), ("Footprint".into(), fp.clone())].into_iter().collect(); props.extend(fields.clone());
            let sym = Sym { refd: refd.clone(), value, lib: lib_id.clone(), at, rot, mirror, unit, body, full, pins, power: false, props, on_board: true, fields, fp, two_pin: ls.two_pin(), ..Default::default() };
            let ix = self.m.symbols.len(); self.m.symbols.push(sym); self.parts.entry(refd.clone()).or_default().push(ix);
            let multi = self.parts[&refd].len() > 1; for j in self.parts[&refd].clone() { self.m.symbols[j].multi = multi }
            self.fields(ix, pd["text"].as_str(), &ls);
        }
    }
    /// Where the reference and value go: the library's placement for an unrotated IC; a computed, readable placement otherwise.
    fn fields(&mut self, ix: usize, mode: Option<&str>, ls: &LibSym) {
        let s = &self.m.symbols[ix]; let (x, y) = s.at; let b = s.body; let (cx, cy) = b.centre(); let (refd, val) = (s.refd.clone(), s.value.clone());
        let sides: HashSet<&str> = s.pins.iter().filter(|p| !p.hidden).map(|p| p.side).collect();
        let horizontal = s.two_pin && sides.iter().all(|x| *x == "left" || *x == "right");
        let (two, rot, mirrored) = (s.two_pin, s.rot, !s.mirror.is_empty());
        let mode = match mode {
            Some(m) => m.to_string(),
            None => {
                // the library's places hold for the part as drawn in the library: a mirrored IC gets its texts placed like a rotated one
                if rot == 0 && !two && !mirrored {
                    for (n, txt) in [("Reference", &refd), ("Value", &val)] {
                        let Some(p) = ls.prop(n) else { continue }; if p.eff.hidden { continue }
                        let (ax, ay) = (x + p.at.0, y - p.at.1);
                        self.m.texts.push(Text { kind: "field", owner: refd.clone(), name: n.into(), text: txt.clone(), bx: text_box(txt, ax, ay, p.eff.size, p.angle.round() as i64, p.eff.hj, p.eff.vj, false), size: p.eff.size, at: (ax, ay), bold: false, note: false, color: None });
                    }
                    return
                }
                (if horizontal { "split" } else if two { "right" } else { "above" }).to_string()
            }
        };
        let mode = if ["right", "left", "above", "below", "split"].contains(&mode.as_str()) { mode } else { self.err(format!("{refd}: text {mode:?} must be right, left, above, below or split")); "right".into() };
        let lay: [(f64, f64, &'static str); 2] = match mode.as_str() {
            "right" => [(b.x1 + 0.7, cy - 1.1, "left"), (b.x1 + 0.7, cy + 1.1, "left")], "left" => [(b.x0 - 0.7, cy - 1.1, "right"), (b.x0 - 0.7, cy + 1.1, "right")],
            "above" => [(cx, b.y0 - 3.1, "center"), (cx, b.y0 - 1.1, "center")], "below" => [(cx, b.y1 + 1.2, "center"), (cx, b.y1 + 3.2, "center")],
            _ => [(cx, b.y0 - 1.1, "center"), (cx, b.y1 + 1.2, "center")] };
        let mut out = vec![];
        for ((ax, ay, hj), (n, txt)) in lay.into_iter().zip([("Reference", &refd), ("Value", &val)]) {
            let (ax, ay) = ((ax * 1000.0).round() / 1000.0, (ay * 1000.0).round() / 1000.0);
            self.m.texts.push(Text { kind: "field", owner: refd.clone(), name: n.into(), text: txt.clone(), bx: text_box(txt, ax, ay, 1.27, 0, hj, "center", false), size: 1.27, at: (ax, ay), bold: false, note: false, color: None });
            out.push((n.to_string(), ax, ay, hj));
        }
        // the library's own justification, when the part is unrotated: the op then only moves the texts
        for n in ["Reference", "Value"] { if let Some(p) = ls.prop(n) { self.m.symbols[ix].lib_hj.insert(n.into(), (p.eff.hj, p.angle.round() as i64)); } }
        self.field_ops.push((ix, out));
    }

    fn add_wire(&mut self, pts: Vec<P>) {
        let mut q: Vec<P> = vec![]; for p in pts { if q.last().map_or(true, |l| !same(*l, p)) { q.push(p) } }
        let mut have: HashSet<((i64, i64), (i64, i64))> = self.m.wires.iter().flat_map(|w| [(key(w.a), key(w.b)), (key(w.b), key(w.a))]).collect();
        let mut run: Vec<P> = vec![];
        for w in q.windows(2) {
            let (a, b) = (w[0], w[1]);
            if have.contains(&(key(a), key(b))) { if run.len() >= 2 { self.polys.push(std::mem::take(&mut run)) } run.clear(); continue } // the same stretch again: keep one
            self.m.wires.push(Wire { a, b }); have.insert((key(a), key(b))); have.insert((key(b), key(a)));
            if run.is_empty() { run.push(a) } run.push(b);
        }
        if run.len() >= 2 { self.polys.push(run) }
    }
    fn add_wires(&mut self) {
        for (i, w) in self.d["wires"].as_array().cloned().unwrap_or_default().iter().enumerate() {
            let Some(a) = w.as_array().filter(|a| a.len() >= 2) else { self.err(format!("wires[{i}]: a wire is a list of 2 or more points (\"REF.PIN\" or [x, y])")); continue };
            let res: Vec<(P, Option<Pin>)> = a.iter().map(|v| self.point(v, &format!("wires[{i}]"))).collect();
            let mut pts = vec![res[0].0];
            for k in 1..res.len() {
                let ((a, pa), (b, pb)) = (&res[k - 1], &res[k]);
                if (a.0 - b.0).abs() > 1e-6 && (a.1 - b.1).abs() > 1e-6 {
                    // an elbow: leave a pin along its own axis, arrive at a pin along its axis
                    let hf = match (pa, pb) { (Some(p), _) => p.side == "left" || p.side == "right", (None, Some(p)) => p.side == "top" || p.side == "bottom", _ => true };
                    pts.push(if hf { (b.0, a.1) } else { (a.0, b.1) });
                }
                pts.push(*b);
            }
            self.add_wire(pts);
        }
    }
    /// {pin | at, net, stub?, dir?} -> (start mm, side, stub mm, net).
    fn stub(&mut self, e: &Value, what: &str, dflt: i64) -> Option<(P, Option<String>, f64, String)> {
        if !e.is_object() { self.err(format!("{what}: {e} is not an object like {{\"pin\": \"U1.3\", \"net\": \"NAME\"}}")); return None }
        let Some(net) = e["net"].as_str().filter(|n| !n.is_empty()).map(str::to_string) else { self.err(format!("{what}: {e} needs net")); return None };
        let stub = if e["stub"].is_null() { dflt } else { match e["stub"].as_i64().filter(|s| *s >= 0) { Some(s) => s, None => { self.err(format!("{what} {net}: stub {} must be a whole number of units >= 0", e["stub"])); dflt } } };
        if !e["pin"].is_null() { let p = self.pin(&e["pin"], &format!("{what} {net}"))?; return Some((p.at, Some(e["dir"].as_str().unwrap_or(p.side).to_string()), stub as f64 * U, net)) }
        if !e["at"].is_null() { let at = self.upt(&e["at"], &format!("{what} {net}")); return Some((at, e["dir"].as_str().map(str::to_string), stub as f64 * U, net)) }
        self.err(format!("{what}: {e} needs pin or at")); None
    }
    fn add_power(&mut self) {
        for e in entries(&self.d["power"]) {
            let Some((start, side, mut stub, net)) = self.stub(&e, "power", 2) else { continue };
            let down = power_down(&net); let want = if down { "bottom" } else { "top" };
            let side = match side { Some(s) => s, None => { if e["stub"].is_null() { stub = 0.0 } want.to_string() } };
            let Some(o) = out_dir(&side) else { self.err(format!("power {net}: dir {side:?} must be left, right, top or bottom")); continue };
            let mut pts = vec![start];
            if stub != 0.0 { pts.push((r4(start.0 + o.0 * stub), r4(start.1 + o.1 * stub))) }
            if side != want {
                if side == "left" || side == "right" {
                    if stub == 0.0 { pts.push((r4(start.0 + o.0 * 2.0 * U), start.1)) }
                    let drop = int(&e["drop"]).unwrap_or(2) as f64 * U; let w = out_dir(want).unwrap(); let l = *pts.last().unwrap();
                    pts.push((l.0, r4(l.1 + w.1 * drop)));
                } else {
                    let on = if e["pin"].is_null() { e["at"].to_string() } else { e["pin"].as_str().unwrap_or("").to_string() };
                    self.err(format!("power {net} on {on}: the pin leaves the part toward the {side}, but {}. Wire the pin sideways to a point first, then give power an \"at\" there", if down { "ground/negative symbols point DOWN" } else { "positive rails point UP" })); continue
                }
            }
            let end = *pts.last().unwrap();
            if pts.len() > 1 { if let Some(p) = e["pin"].as_str() { self.stub_ends.push((pts.clone(), format!("{net} symbol of {p}"))) } self.add_wire(pts) }
            self.power_symbol(&net, end, &e);
        }
    }
    fn power_symbol(&mut self, net: &str, at: P, e: &Value) {
        let down = power_down(net);
        let mut base = if self.libs.load("power", net).is_some() { net.to_string() } else { (if down { "GND" } else { "VDD" }).to_string() };
        if let Some(s) = e["symbol"].as_str() { base = s.rsplit(':').next().unwrap_or(s).to_string() }
        let Some(ls) = self.libs.load("power", &base) else { self.err(format!("power {net}: no power:{base} symbol")); return };
        let b = ls.geom(1, 1).body; let body = B::new(at.0 + b.0, at.1 - b.1, at.0 + b.2, at.1 - b.3);
        let pin = Pin { number: "1".into(), name: net.into(), ty: "power_in".into(), at, inner: at, side: if down { "top" } else { "bottom" }, hidden: true, refd: "#PWR".into() };
        self.powers.push(self.m.symbols.len());
        self.m.symbols.push(Sym { refd: "#PWR".into(), value: net.into(), lib: format!("power:{base}"), at, unit: 1, body, full: body, pins: vec![pin], power: true, on_board: true, ..Default::default() });
        if let Some(vp) = ls.prop("Value") { let (ax, ay) = (at.0 + vp.at.0, at.1 - vp.at.1);
            self.m.texts.push(Text { kind: "field", owner: "#PWR".into(), name: "Value".into(), text: net.into(), bx: text_box(net, ax, ay, 1.27, 0, "center", "center", false), size: 1.27, at: (ax, ay), bold: false, note: false, color: None }) }
    }
    fn add_labels(&mut self) {
        for e in entries(&self.d["labels"]) {
            let Some((start, side, stub, net)) = self.stub(&e, "label", 2) else { continue };
            let side = side.unwrap_or_else(|| "right".into());
            let Some(o) = out_dir(&side) else { self.err(format!("label {net}: dir {side:?} must be left, right, top or bottom")); continue };
            let end = (r4(start.0 + o.0 * stub), r4(start.1 + o.1 * stub));
            if stub != 0.0 { self.add_wire(vec![start, end]); if let Some(p) = e["pin"].as_str() { self.stub_ends.push((vec![start, end], format!("label {net} of {p}"))) } }
            let kind = if e["global"].as_bool() == Some(true) { "global_label" } else { "label" };
            let (bx, sd) = label_box(kind, &net, end, spin_angle(&side), 1.27);
            self.m.labels.push(Label { kind, text: net, at: end, angle: spin_angle(&side), size: 1.27, bx, side: sd });
        }
    }
    fn add_nc(&mut self) { for n in self.d["nc"].as_array().cloned().unwrap_or_default() { if let Some(p) = self.pin(&n, "nc") { self.m.noconn.push(p.at) } } }
    fn add_flags(&mut self) {
        for (i, f) in self.d["flags"].as_array().cloned().unwrap_or_default().iter().enumerate() {
            let at = self.point(f, &format!("flags[{i}]")).0;
            let Some(ls) = self.libs.load("power", "PWR_FLAG") else { self.err("no power:PWR_FLAG symbol in the libraries".into()); return };
            let b = ls.geom(1, 1).body; let body = B::new(at.0 + b.0, at.1 - b.1, at.0 + b.2, at.1 - b.3);
            self.flags.push(self.m.symbols.len());
            self.m.symbols.push(Sym { refd: "#FLG".into(), value: "PWR_FLAG".into(), lib: "power:PWR_FLAG".into(), at, unit: 1, body, full: body, power: true, on_board: true,
                pins: vec![Pin { number: "1".into(), name: "pwr".into(), ty: "power_out".into(), at, inner: at, side: "bottom", hidden: false, refd: "#FLG".into() }], ..Default::default() });
            let ty = at.1 - ls.prop("Value").map_or(0.0, |p| p.at.1);
            self.m.texts.push(Text { kind: "field", owner: "#FLG".into(), name: "Value".into(), text: "PWR_FLAG".into(), bx: text_box("PWR_FLAG", at.0, ty, 1.27, 0, "center", "center", false), size: 1.27, at: (at.0, ty), bold: false, note: false, color: None });
        }
    }
    fn add_blocks(&mut self) {
        for (i, b) in self.d["blocks"].as_array().cloned().unwrap_or_default().iter().enumerate() {
            let Some(bx) = b["box"].as_array().filter(|a| a.len() == 4) else { self.err(format!("blocks[{i}]: box is [x0, y0, x1, y1] in units")); continue };
            let t = b["title"].as_str().unwrap_or("").trim().to_string();
            let a = self.upt(&json!([bx[0], bx[1]]), &format!("block {t}")); let c = self.upt(&json!([bx[2], bx[3]]), &format!("block {t}"));
            let r = B::new(a.0, a.1, c.0, c.1); self.m.rects.push(r);
            let colour = match rgb(b["color"].as_str().unwrap_or("grey")) { Ok(c) => c, Err(e) => { self.err(e); rgb("grey").unwrap() } };
            self.blocks.push((r, t.clone(), colour));
            if t.is_empty() { self.err(format!("blocks[{i}]: needs a title")); continue }
            let at = (r.x0 + 1.9, r.y0 + 2.4);
            self.m.texts.push(Text { kind: "text", owner: String::new(), name: String::new(), text: t.clone(), bx: text_box(&t, at.0, at.1, 2.2, 0, "left", "center", true), size: 2.2, at, bold: true, note: false, color: None });
        }
        for (i, n) in self.d["notes"].as_array().cloned().unwrap_or_default().iter().enumerate() {
            if n.is_string() { self.err("notes as plain strings are placed for you only when the blocks carry their own content; otherwise give {\"text\", \"at\"}".into()); continue }
            let at = self.upt(&n["at"], &format!("notes[{i}]")); let size = n["size"].as_f64().unwrap_or(1.27); let bold = n["bold"].as_bool() == Some(true);
            let color = match n["color"].as_str() { Some(c) => match rgb(c) { Ok(c) => Some(c), Err(e) => { self.err(e); None } }, None => None };
            let t = n["text"].as_str().unwrap_or("").to_string();
            self.m.texts.push(Text { kind: "text", owner: String::new(), name: String::new(), bx: text_box(&t, at.0, at.1, size, 0, "left", "center", bold), text: t, size, at, bold, note: true, color });
        }
        for sw in self.d["_legend"].as_array().cloned().unwrap_or_default() {
            let a = self.upt(&sw["at"], "legend"); let c = rgb(sw["color"].as_str().unwrap_or("grey")).unwrap_or((0.3, 0.3, 0.3));
            self.legend.push((B::new(a.0, a.1 - 0.45, a.0 + 3.0 * U, a.1 + 0.45), c));
        }
    }
    /// A dot wherever three or more wire ends or pins meet, a wire ends on a pin another wire also reaches, or a wire ends in the middle of another.
    fn add_junctions(&mut self) {
        let mut ends: HashMap<(i64, i64), (P, usize)> = HashMap::new();
        for w in &self.m.wires { for e in [w.a, w.b] { ends.entry(key(e)).or_insert((e, 0)).1 += 1 } }
        let pins: HashSet<(i64, i64)> = self.m.symbols.iter().flat_map(|s| s.pins.iter().map(|p| key(p.at))).collect();
        let mut js: Vec<P> = ends.iter().filter(|(k, (e, n))| *n >= 3 || (*n == 2 && pins.contains(*k)) || self.m.wires.iter().any(|w| on_segment(*e, w.a, w.b))).map(|(_, (e, _))| *e).collect();
        js.sort_by(|a, b| a.partial_cmp(b).unwrap());
        self.m.junctions = js;
    }

    /// Something at this point a pin there connects to: a wire, a label, a power symbol.
    pub fn touches(&self, p: P) -> bool {
        self.m.wires.iter().any(|w| same(p, w.a) || same(p, w.b) || on_segment(p, w.a, w.b)) || self.m.labels.iter().any(|l| same(l.at, p)) || self.powers.iter().any(|i| same(self.m.symbols[*i].at, p))
    }

    /// The nets as KiCad will see them: {name: sorted REF.PIN} and per net its names, pins, flag, power symbol.
    pub fn nets(&self) -> (BTreeMap<String, Vec<String>>, BTreeMap<String, NetInfo>) {
        let mut parent: HashMap<(i64, i64), (i64, i64)> = HashMap::new();
        fn find(par: &mut HashMap<(i64, i64), (i64, i64)>, a: (i64, i64)) -> (i64, i64) {
            par.entry(a).or_insert(a); let mut a = a;
            while par[&a] != a { let g = par[&par[&a]]; par.insert(a, g); a = g }
            a
        }
        fn union(par: &mut HashMap<(i64, i64), (i64, i64)>, a: (i64, i64), b: (i64, i64)) { let (ra, rb) = (find(par, a), find(par, b)); par.insert(ra, rb); }
        let m = &self.m;
        for w in &m.wires { union(&mut parent, key(w.a), key(w.b)) }
        let mut pts: Vec<P> = m.wires.iter().flat_map(|w| [w.a, w.b]).collect();
        pts.extend(m.symbols.iter().flat_map(|s| s.pins.iter().map(|p| p.at))); pts.extend(m.labels.iter().map(|l| l.at));
        for p in &pts { find(&mut parent, key(*p)); for w in &m.wires { if on_segment(*p, w.a, w.b) { union(&mut parent, key(*p), key(w.a)) } } }
        let mut by_name: HashMap<String, (i64, i64)> = HashMap::new();
        let named: Vec<(P, String)> = m.labels.iter().map(|l| (l.at, l.text.clone())).chain(self.powers.iter().map(|i| (m.symbols[*i].at, m.symbols[*i].value.clone()))).collect();
        for (at, n) in &named { // the same name anywhere is one net
            let r = find(&mut parent, key(*at));
            if let Some(o) = by_name.get(n).copied() { union(&mut parent, r, o) }
            let r = find(&mut parent, key(*at)); by_name.insert(n.clone(), r);
        }
        let mut groups: Vec<((i64, i64), Vec<Pin>)> = vec![];
        for s in m.symbols.iter().filter(|s| !s.power) { for p in &s.pins { let r = find(&mut parent, key(p.at)); match groups.iter_mut().find(|g| g.0 == r) { Some(g) => g.1.push(p.clone()), None => groups.push((r, vec![p.clone()])) } } }
        let flagged: HashSet<(i64, i64)> = self.flags.iter().map(|i| find(&mut parent, key(m.symbols[*i].at))).collect();
        let mut lab: HashMap<(i64, i64), BTreeSet<String>> = HashMap::new(); let mut pwn: HashMap<(i64, i64), BTreeSet<String>> = HashMap::new();
        for l in &m.labels { let r = find(&mut parent, key(l.at)); lab.entry(r).or_default().insert(l.text.clone()); }
        for i in &self.powers { let r = find(&mut parent, key(m.symbols[*i].at)); pwn.entry(r).or_default().insert(m.symbols[*i].value.clone()); }
        let (mut out, mut info): (BTreeMap<String, Vec<String>>, BTreeMap<String, NetInfo>) = (BTreeMap::new(), BTreeMap::new());
        for (root, ps) in groups {
            let pw = pwn.get(&root).cloned().unwrap_or_default(); let lb = lab.get(&root).cloned().unwrap_or_default();
            let nset: Vec<String> = pw.iter().cloned().chain(lb.difference(&pw).cloned()).collect();
            let mut ids: Vec<String> = ps.iter().map(|p| format!("{}.{}", p.refd, p.number)).collect(); ids.sort(); ids.dedup();
            let name = nset.first().cloned().unwrap_or_else(|| if ids.len() == 1 && !self.touches(ps[0].at) { format!("unconnected-({})", ids[0]) } else { format!("Net-({})", ids[0]) });
            let e = out.entry(name.clone()).or_default(); e.extend(ids); e.sort(); e.dedup();
            info.insert(name, NetInfo { names: nset, pins: ps, flag: flagged.contains(&root), power: !pw.is_empty() });
        }
        (out, info)
    }
}
#[derive(Clone, Debug)]
pub struct NetInfo { pub names: Vec<String>, pub pins: Vec<Pin>, pub flag: bool, pub power: bool }

/// KiCad's default pin conflict table (ERC > Pin Conflicts Map): '.' fine, 'w' warning, 'e' error; rows and columns in PIN_TYPES order.
const PIN_MAP: [&str; 12] = ["......w....e", ".e.w..w.eeee", "......w.w.we", ".w....wwewwe", "......w....e", "...........e", "wwwww.wwwwwe", "...w..w....e", ".ewe..w.eeee", ".e.w..w.e..e", ".eww..w.e..e", "eeeeeeeeeeee"];
/// "warning", "error" or None for two pin types on one net.
pub fn pin_conflict(a: &str, b: &str) -> Option<&'static str> {
    let (i, j) = (PIN_TYPES.iter().position(|t| *t == a)?, PIN_TYPES.iter().position(|t| *t == b)?);
    match PIN_MAP[i].as_bytes()[j] { b'w' => Some("warning"), b'e' => Some("error"), _ => None }
}
const PIN_CONFLICT_FIX: &str = "check the net against the circuit; if these pins really belong together the conflict is in the symbol's pin type: copy it with {localsym: {symbol, pins: {N: type}}} typed for how this design uses it";
const PIN_CONFLICT_FIX_FLAG: &str = "the rail needs its PWR_FLAG and the pin is strapped to the rail on purpose: no drawing removes this; copy the symbol with {localsym: {symbol, pins: {N: \"input\"}}} (a strap pin is an input)";

/// Everything wrong with a plan, found without KiCad: geometry (the audit's own checks), electrical rules, and the netlist.
pub fn findings(plan: &mut Plan, expect: Option<&[(String, Vec<String>)]>, partial: bool) -> (Vec<Finding>, BTreeMap<String, Vec<String>>) {
    let mut f: Vec<Finding> = plan.errors.iter().map(|e| Finding::new("plan_error", e.clone(), None, "")).collect();
    if !plan.errors.is_empty() { return (f, BTreeMap::new()) }
    if let Some(fit) = &plan.fit { f.push(Finding::new("no_room", fit.clone(), None, "")) }
    au::audit(&plan.m, &mut f);
    if plan.fit.is_some() { f.retain(|x| x.kind != "out_of_bounds") } // they only repeat that the blocks do not fit
    let m = &plan.m;
    for (t, at) in m.texts.iter().map(|t| (&t.text, t.at)).chain(m.labels.iter().map(|l| (&l.text, l.at))) {
        if t.chars().any(|c| (c as u32) > 126 || ((c as u32) < 32 && c != '\n')) { f.push(Finding::new("odd_character", format!("{t:?} has a character outside plain ASCII: KiCad's stroke font may draw it as a box"), Some(at), "use plain ASCII (-, u for micro, Ohm or R, deg)")) }
    }
    for poly in &plan.polys {
        let n: f64 = poly.windows(2).map(|w| (w[0].0 - w[1].0).hypot(w[0].1 - w[1].1)).sum(); let (a, z) = (poly[0], poly[poly.len() - 1]); let direct = (a.0 - z.0).abs() + (a.1 - z.1).abs();
        if n > 40.0 * U && n > 2.2 * direct.max(U) { f.push(Finding::advice("wire_detour", format!("the wire from {} to {} runs {:.0} units for a distance of {:.0}", pt(a), pt(z), n / U, direct / U), Some(a), "advice: move one of the parts so the wire is short and straight, or end both sides in the same label")) }
        else if n > 70.0 * U { f.push(Finding::advice("wire_long", format!("the wire from {} to {} is {:.0} units long", pt(a), pt(z), n / U), Some(a), "advice: put the parts next to each other, or use a label at both ends")) }
    }
    // wires that cross without connecting: often a small move uncrosses them
    let hs: Vec<&Wire> = m.wires.iter().filter(|w| (w.a.1 - w.b.1).abs() < 1e-3).collect(); let vs: Vec<&Wire> = m.wires.iter().filter(|w| (w.a.0 - w.b.0).abs() < 1e-3).collect();
    for h in &hs { for v in &vs { let (x, y) = (v.a.0, h.a.1);
        if h.a.0.min(h.b.0) + 0.1 < x && x < h.a.0.max(h.b.0) - 0.1 && v.a.1.min(v.b.1) + 0.1 < y && y < v.a.1.max(v.b.1) - 0.1 {
            f.push(Finding::advice("wire_cross", format!("two wires cross at {}", pt((x, y))), None, "advice: see whether swapping two neighbours, taking the outer line around, or a label removes the crossing; leave it when the alternatives are longer or less clear")) } } }
    // texts that almost touch: KiCad draws them a little wider than estimated here
    let its: Vec<(B, Option<&str>, String, P)> = m.texts.iter().filter(|t| !t.note).map(|t| (t.bx, (!t.owner.is_empty()).then_some(t.owner.as_str()), if t.kind == "field" { format!("{} \"{}\"", t.owner, t.text.chars().take(20).collect::<String>()) } else { format!("text \"{}\"", t.text.chars().take(20).collect::<String>()) }, t.at))
        .chain(m.labels.iter().map(|l| (l.bx, None, format!("label {}", l.text), l.at))).collect();
    for (i, (ba, oa, na, pa)) in its.iter().enumerate() {
        for (bb, ob, nb, pb) in &its[i + 1..] {
            if let (Some(a), Some(b)) = (oa, ob) { if a == b && !a.starts_with('#') { continue } }
            if ba.overlap(bb) > 0.25 { continue } // reported as text_overlap
            let gx = (ba.x0 - bb.x1).max(bb.x0 - ba.x1); let gy = (ba.y0 - bb.y1).max(bb.y0 - ba.y1);
            if gy < -0.3 && (-0.3..1.2).contains(&gx) { f.push(Finding::advice("text_tight", format!("{na} at {} and {nb} at {} are side by side with less than a character between them", pt(*pa), pt(*pb)), None, "advice: move one of them 2 units apart (a part, a power symbol or flag position, or \"text\" on a part) so they do not read as one word")) }
        }
    }
    let (nets, info) = plan.nets();
    let nc: HashSet<(i64, i64)> = m.noconn.iter().map(|p| key(*p)).collect();
    for (name, i) in &info {
        let ps = &i.pins;
        if i.names.len() > 1 { f.push(Finding::new("net_names", format!("one net carries several names: {} (pins {}): two labels/power symbols are wired together", i.names.join(", "), nets[name].iter().take(6).cloned().collect::<Vec<_>>().join(" ")), Some(ps[0].at), "remove one name or separate the nets")) }
        for p in ps {
            let pid = format!("{}.{}", p.refd, p.number); let alone = ps.len() == 1 && !plan.touches(p.at);
            if p.ty == "no_connect" { continue }
            if alone && !nc.contains(&key(p.at)) && !p.hidden { f.push(Finding::new("pin_unconnected", format!("{pid} ({}) at {} is connected to nothing", p.name, pt(p.at)), Some(p.at), "wire it, give it a label or power symbol, or list it in nc")) }
            if nc.contains(&key(p.at)) && !alone && ps.len() > 1 { f.push(Finding::new("nc_connected", format!("{pid} is in nc but is wired to {}", nets[name].iter().filter(|x| **x != pid).cloned().collect::<Vec<_>>().join(" ").chars().take(60).collect::<String>()), Some(p.at), "remove it from nc or remove the wire")) }
        }
        if ps.len() == 1 && plan.touches(ps[0].at) && i.names.is_empty() && !nc.contains(&key(ps[0].at)) { f.push(Finding::new("dangling", format!("{}.{} has a wire that goes nowhere", ps[0].refd, ps[0].number), Some(ps[0].at), "finish the wire at another pin, a label or a power symbol")) }
        if ps.len() == 1 && !i.names.is_empty() && !i.power && !partial && m.labels.iter().filter(|l| l.text == i.names[0]).count() < 2 {
            f.push(Finding::new("label_once", format!("label {} appears once, on {}.{}: the other end is missing", i.names[0], ps[0].refd, ps[0].number), Some(ps[0].at), "put the same label on the pins it connects to"))
        }
        let needs: Vec<&Pin> = ps.iter().filter(|p| p.ty == "power_in").collect(); let drives: Vec<&Pin> = ps.iter().filter(|p| p.ty == "power_out").collect();
        if !needs.is_empty() && drives.is_empty() && !i.flag { f.push(Finding::new("needs_pwr_flag", format!("net {name}: power input {}.{} has no power output on the net (ERC: power_pin_not_driven)", needs[0].refd, needs[0].number), Some(needs[0].at), &format!("add one flag on this net, e.g. \"flags\": [\"{}.{}\"] or a point on its wire", needs[0].refd, needs[0].number))) }
        else if i.power && needs.is_empty() && drives.is_empty() && !i.flag { f.push(Finding::new("needs_pwr_flag", format!("net {name}: it carries a power symbol (itself a power input) and nothing on the net is a power output (ERC: power_pin_not_driven)"), Some(ps[0].at), "add one flag on a wire of this net; or, if no IC supply pin is on this net, name it with labels instead of power symbols")) }
        if !drives.is_empty() && i.flag { f.push(Finding::new("flag_not_needed", format!("net {name} already has a power output ({}.{}): a PWR_FLAG here makes ERC report two outputs joined", drives[0].refd, drives[0].number), Some(drives[0].at), "remove the flag from this net")) }
        // KiCad's pin conflict table, pin against pin on one net (a PWR_FLAG counts as a power output)
        let mut typed: Vec<(String, String, Option<P>)> = ps.iter().filter(|p| p.ty != "no_connect" || ps.len() > 1).map(|p| (p.ty.clone(), format!("{}.{}", p.refd, p.number), Some(p.at))).collect();
        if i.flag { typed.push(("power_out".into(), "PWR_FLAG".into(), ps.first().map(|p| p.at))) }
        let mut seen: HashSet<(&str, String, String)> = HashSet::new();
        for a in 0..typed.len() { for b in a + 1..typed.len() {
            let Some(sev) = pin_conflict(&typed[a].0, &typed[b].0) else { continue };
            let (mut x, mut y) = (typed[a].0.clone(), typed[b].0.clone()); if x > y { std::mem::swap(&mut x, &mut y) }
            if !seen.insert((sev, x, y)) { continue } // one line per kind of clash on a net
            let flag = typed[a].1 == "PWR_FLAG" || typed[b].1 == "PWR_FLAG";
            if flag && typed[a].0 == "power_out" && typed[b].0 == "power_out" { continue } // flag_not_needed says it
            f.push(Finding::new("pin_conflict", format!("net {name}: {} ({}) with {} ({}): ERC pin_to_pin {sev}", typed[a].1, typed[a].0, typed[b].1, typed[b].0), if typed[a].1 != "PWR_FLAG" { typed[a].2 } else { typed[b].2 }, if flag { PIN_CONFLICT_FIX_FLAG } else { PIN_CONFLICT_FIX }));
        } }
    }
    let pin_pts: HashSet<(i64, i64)> = m.symbols.iter().flat_map(|s| s.pins.iter().map(|p| key(p.at))).collect();
    // labels and flags that touch nothing
    for l in &m.labels { if !m.wires.iter().any(|w| same(l.at, w.a) || same(l.at, w.b) || on_segment(l.at, w.a, w.b)) && !pin_pts.contains(&key(l.at)) { f.push(Finding::new("label_dangling", format!("label {} at {} touches no wire or pin", l.text, pt(l.at)), Some(l.at), "anchor it on a pin or wire")) } }
    for &fi in &plan.flags { let a = &m.symbols[fi];
        if !plan.touches(a.at) && !m.symbols.iter().enumerate().any(|(j, s)| j != fi && s.pins.iter().any(|p| same(p.at, a.at))) { f.push(Finding::new("flag_dangling", format!("PWR_FLAG at {} touches no wire or pin", pt(a.at)), Some(a.at), "put it on a pin or on a wire of the rail")) } }
    let plain: BTreeSet<&str> = m.labels.iter().filter(|l| l.kind == "label").map(|l| l.text.as_str()).collect();
    let other: BTreeSet<&str> = plan.powers.iter().map(|i| m.symbols[*i].value.as_str()).chain(m.labels.iter().filter(|l| l.kind == "global_label").map(|l| l.text.as_str())).collect();
    for n in plain.intersection(&other) { f.push(Finding::new("name_mix", format!("{n} is the name of a plain label and of a power symbol or global label: KiCad keeps those as two nets (/{n} and {n})"), m.labels.iter().find(|l| l.text == *n && l.kind == "label").map(|l| l.at), "use power entries for every end of a rail, or make every label of this net global")) }
    // a wire end that touches nothing (ERC: unconnected_wire_endpoint)
    let lab_pts: HashSet<(i64, i64)> = m.labels.iter().map(|l| key(l.at)).collect();
    for (wi, w) in m.wires.iter().enumerate() { for q in [w.a, w.b] {
        if pin_pts.contains(&key(q)) || lab_pts.contains(&key(q)) || nc.contains(&key(q)) { continue }
        if m.wires.iter().enumerate().any(|(oi, o)| oi != wi && (same(q, o.a) || same(q, o.b) || on_segment(q, o.a, o.b))) { continue }
        f.push(Finding::new("wire_end_free", format!("the wire {} -> {} ends at {} on nothing (ERC: unconnected_wire_endpoint)", pt(w.a), pt(w.b), pt(q)), Some(q), "end the wire exactly on a pin, another wire, a label, a power symbol or a flag (a flag in the middle of a tail leaves the tail end free: put it on the end)"));
    } }
    // a stub made for a power symbol or label must end in free space: ending on another wire or pin joins the two
    for (pts, what) in &plan.stub_ends {
        let own: HashSet<((i64, i64), (i64, i64))> = pts.windows(2).flat_map(|w| [(key(w[0]), key(w[1])), (key(w[1]), key(w[0]))]).collect();
        for q in &pts[1..] {
            let hit = m.wires.iter().find(|w| !own.contains(&(key(w.a), key(w.b))) && (same(*q, w.a) || same(*q, w.b) || on_segment(*q, w.a, w.b)));
            let pin = m.symbols.iter().filter(|s| !s.power).flat_map(|s| s.pins.iter()).find(|p| same(p.at, *q));
            if hit.is_some() || pin.is_some() {
                f.push(Finding::new("stub_joins", format!("the stub of the {what} ends on {} and joins it", pin.map(|p| format!("{}.{}", p.refd, p.number)).unwrap_or_else(|| { let h = hit.unwrap(); format!("the wire {} -> {}", pt(h.a), pt(h.b)) })), Some(*q), "give this entry another \"stub\" length (or \"drop\" for a power symbol on a side pin), or move the neighbour, so the stub ends in free space"));
                break
            }
        }
    }
    // a wire over a pin it does not end on is connected to it by KiCad
    for w in &m.wires { for s in m.symbols.iter().filter(|s| !s.power) { for p in &s.pins { if on_segment(p.at, w.a, w.b) {
        f.push(Finding::new("wire_over_pin", format!("wire {} -> {} passes over the tip of {}.{} at {} and will connect to it", pt(w.a), pt(w.b), p.refd, p.number, pt(p.at)), Some(p.at), "if the connection is intended, end this wire at the pin (\"REF.PIN\") and start the next one there; otherwise move the wire or the part")) } } } }
    for s in m.symbols.iter().filter(|s| !s.power) { if s.fields.get("MPN").map_or(true, |x| x.is_empty()) { f.push(Finding::new("no_mpn", format!("{} has no MPN (give \"mpn\")", s.refd), Some(s.at), "")) } }
    if let Some(expect) = expect {
        let expect: Vec<(String, Vec<String>)> = if partial { // only the parts drawn so far: the rest of each net is still to come
            expect.iter().map(|(n, ps)| (n.clone(), ps.iter().filter(|p| plan.parts.contains_key(p.split('.').next().unwrap_or(""))).cloned().collect::<Vec<_>>())).filter(|(_, ps)| !ps.is_empty()).collect() } else { expect.to_vec() };
        for (k, net, msg) in au::diff_nets(&expect, &nets) {
            if partial && k == "net_split" && !au::auto_name(&net) { continue } // a named net's pieces join by name once every block is drawn
            f.push(Finding::new(&k, msg, None, ""));
        }
        let exp_refs: BTreeSet<&str> = expect.iter().flat_map(|(_, ps)| ps.iter().map(|p| p.split('.').next().unwrap_or(""))).collect();
        for r in &exp_refs { if !plan.parts.contains_key(*r) { f.push(Finding::new("part_missing", format!("{r}: in the expected netlist but not in parts"), None, "")) } }
        if !partial { for r in plan.parts.keys() { if !exp_refs.contains(r.as_str()) { f.push(Finding::new("part_extra", format!("{r}: in parts but in no expected net"), None, "")) } } }
    }
    (f, nets)
}

/// Millimetre points in a message, `(12.70, 25.40)` and `[x0,y0 .. x1,y1]`, rewritten in the plan's own units.
pub fn to_units(msg: &str, plan: &Plan) -> String {
    let mut out = String::new(); let mut rest = msg;
    let num = |s: &str| -> Option<f64> { let s = s.trim(); if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'-') || !s.contains('.') { return None } s.parse().ok() };
    while let Some(i) = rest.find(['(', '[']) {
        let close = if rest.as_bytes()[i] == b'(' { ')' } else { ']' };
        let Some(j) = rest[i..].find(close).map(|j| j + i) else { break };
        let inner = &rest[i + 1..j];
        let rep = if close == ')' { inner.split_once(", ").and_then(|(a, b)| Some((num(a)?, num(b)?))).map(|p| { let v = plan.place_of(p); let xy = |a: &Value| format!("[{}, {}]", a[0], a[1]); match v.get("block") { Some(b) => format!("{} in \"{}\"", xy(&v["at"]), b.as_str().unwrap_or("")), None => format!("sheet {}", xy(&v["sheet"])) } }) }
            else { inner.split_once(" .. ").and_then(|(a, b)| { let (x0, y0) = a.split_once(',')?; let (x1, y1) = b.split_once(',')?; Some([num(x0)?, num(y0)?, num(x1)?, num(y1)?]) }).map(|v| format!("sheet box [{:.4},{:.4} .. {:.4},{:.4}]", v[0] / U, v[1] / U, v[2] / U, v[3] / U).replace(".0000", "")) };
        match rep { Some(r) => { out.push_str(&rest[..i]); out.push_str(&r); rest = &rest[j + 1..] }, None => { out.push_str(&rest[..=i]); rest = &rest[i + 1..] } }
    }
    out.push_str(rest); out
}

/// A `set` that puts a placed part's reference and value where the plan says, drawn horizontally.
fn field_set_op(s: &Sym, lay: &Lay) -> Value {
    let ang = if s.rot.rem_euclid(180) == 90 { 90 } else { 0 };
    // KiCad draws a field through its symbol's transform: at 90 (text angle 90) and at 180 the left/right justification comes out mirrored,
    // and once more by a mirror "y" (the texts are drawn horizontally; a mirror "x" leaves a horizontal text's justification)
    let flipped = (s.rot == 90 || s.rot == 180) != (s.mirror == "y");
    let mut raw = Map::new();
    for (n, ax, ay, hj) in lay {
        let hj = if flipped { match *hj { "left" => "right", "right" => "left", o => o } } else { hj };
        let mut t = json!({"position": xy_nm((*ax, *ay))});
        if !(s.rot == 0 && s.mirror.is_empty() && s.lib_hj.get(n) == Some(&(hj, 0))) { t["attributes"] = json!({"angle": {"value_degrees": ang}, "horizontal_alignment": format!("HA_{}", hj.to_uppercase()), "vertical_alignment": "VA_CENTER"}) }
        raw.insert(if n == "Reference" { "reference_field".into() } else { "value_field".into() }, json!({"text": t}));
    }
    // one unit of a multi-unit part is named by its unit: the reference alone would move the texts of every unit to one place
    json!({"set": if s.multi { json!({"kind": "symbol", "ref": s.refd, "unit": s.unit}) } else { json!([s.refd]) }, "raw": raw})
}

const ST: &str = "type.googleapis.com/kiapi.schematic.types.";
/// The plan as `kicad_edit` ops, in the order they must run.
pub fn ops(plan: &Plan) -> Vec<Value> {
    let m = &plan.m;
    let mut syms = vec![];
    for s in m.symbols.iter().filter(|s| !s.power) {
        let mut it = json!({"lib": s.lib, "ref": s.refd, "value": s.value, "at": [s.at.0, s.at.1]});
        if s.rot != 0 { it["rot"] = json!(s.rot) } if !s.mirror.is_empty() { it["mirror"] = json!(s.mirror) } if s.unit != 1 { it["unit"] = json!(s.unit) }
        if !s.fp.is_empty() { it["footprint"] = json!(s.fp) } if !s.fields.is_empty() { it["fields"] = json!(s.fields) }
        syms.push(json!({"symbol": it}));
    }
    for (n, i) in plan.powers.iter().enumerate() { let s = &m.symbols[*i]; syms.push(json!({"symbol": {"lib": s.lib, "ref": format!("#PWR{:03}", n + 1), "value": s.value, "at": [s.at.0, s.at.1]}})) }
    for (n, i) in plan.flags.iter().enumerate() { let s = &m.symbols[*i]; syms.push(json!({"symbol": {"lib": "power:PWR_FLAG", "ref": format!("#FLG{:03}", n + 1), "value": "PWR_FLAG", "at": [s.at.0, s.at.1]}})) }
    let mut wires: Vec<Value> = plan.polys.iter().map(|p| json!({"wire": p.iter().map(|q| json!([q.0, q.1])).collect::<Vec<_>>()})).collect();
    wires.extend(m.junctions.iter().map(|j| json!({"junction": [j.0, j.1]})));
    for l in &m.labels { wires.push(json!({"label": {"text": l.text, "at": [l.at.0, l.at.1], "type": if l.kind == "global_label" { "global" } else { "local" }, "dir": match l.side { "top" => "up", "bottom" => "down", s => s }}})) }
    wires.extend(m.noconn.iter().map(|n| json!({"no_connect": [n.0, n.1]})));
    let mut gfx = vec![];
    for (r, title, c) in &plan.blocks {
        gfx.push(json!({"@type": format!("{ST}SchematicGraphicShape"), "shape": {"attributes": {"stroke": {"width": {"value_nm": "200000"}, "style": "SLS_DASH", "color": col(*c)}, "fill": {"fill_type": "GFT_UNFILLED"}}, "rectangle": {"top_left": xy_nm((r.x0, r.y0)), "bottom_right": xy_nm((r.x1, r.y1))}}}));
        if !title.is_empty() { gfx.push(json!({"@type": format!("{ST}SchematicText"), "text": {"position": xy_nm((r.x0 + 1.9, r.y0 + 2.4)), "text": title, "attributes": {"size": xy_nm((2.2, 2.2)), "bold": true, "horizontal_alignment": "HA_LEFT", "vertical_alignment": "VA_CENTER", "color": col(*c)}}})) }
    }
    for t in m.texts.iter().filter(|t| t.note) {
        let mut a = json!({"size": xy_nm((t.size, t.size)), "horizontal_alignment": "HA_LEFT", "vertical_alignment": "VA_CENTER", "color": col(t.color.unwrap_or((0.2, 0.2, 0.2)))});
        if t.bold { a["bold"] = json!(true) }
        gfx.push(json!({"@type": format!("{ST}SchematicText"), "text": {"position": xy_nm(t.at), "text": t.text, "attributes": a}}));
    }
    for (r, c) in &plan.legend { gfx.push(json!({"@type": format!("{ST}SchematicGraphicShape"), "shape": {"attributes": {"stroke": {"width": {"value_nm": "100000"}, "style": "SLS_SOLID", "color": col(*c)}, "fill": {"fill_type": "GFT_FILLED_WITH_COLOR", "color": col(*c)}}, "rectangle": {"top_left": xy_nm((r.x0, r.y0)), "bottom_right": xy_nm((r.x1, r.y1))}}})) }
    let mut out = vec![];
    if !syms.is_empty() { out.push(json!({"add": syms, "fit": false})) }
    if !wires.is_empty() { out.push(json!({"add": wires, "fit": false})) }
    out.extend(plan.field_ops.iter().map(|(i, lay)| field_set_op(&m.symbols[*i], lay)));
    if !gfx.is_empty() { out.push(json!({"add": gfx, "fit": false})) }
    let ncs: Vec<Value> = plan.d["netclasses"].as_array().cloned().unwrap_or_default();
    if !ncs.is_empty() {
        let (mut classes, mut pats) = (vec![], vec![]);
        for nc in &ncs {
            let c = rgb(nc["color"].as_str().unwrap_or("grey")).unwrap_or((0.3, 0.3, 0.3));
            classes.push(json!({"name": nc["name"], "type": "NCT_EXPLICIT", "schematic": {"color": col(c)}}));
            for n in nc["nets"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                // a net named by a label on the root sheet is "/NAME", by a power symbol or global label "NAME": "*NAME" matches both
                let power = plan.powers.iter().any(|i| m.symbols[*i].value == n);
                pats.push(json!({"pattern": if power || n.starts_with('*') || n.starts_with('/') { n.to_string() } else { format!("*{n}") }, "netclass": nc["name"]}));
            }
        }
        out.push(json!({"ipc": {"type": "SetNetClasses", "message": {"project": "$project", "merge_mode": "MMM_MERGE", "net_classes": classes}}}));
        out.push(json!({"ipc": {"type": "SetNetClassAssignments", "message": {"project": "$project", "merge_mode": "MMM_REPLACE", "pattern_assignments": pats}}}));
    }
    out
}

/// Ops that empty a saved sheet so a plan is drawn on a clean page: selectors for what `kicad_edit` matches, ids for drawings. Each one
/// is `optional`: what an earlier one took with it (KiCad drops a wire's junctions with the wire) is not an error.
pub fn clear_ops(text: &[u8]) -> Vec<Value> {
    let Some(forms) = sexpr::forms(text) else { return vec![] };
    let forms: Vec<Sx> = forms.iter().map(|f| sexpr::parse(f)).collect();
    let has = |n: &[&str]| forms.iter().any(|f| n.contains(&f.name()));
    let mut ops = vec![];
    if has(&["symbol"]) { ops.push(json!({"delete": {"kind": "symbol", "ref": "*"}})) }
    if has(&["wire", "bus"]) { ops.push(json!({"delete": {"kind": "wire", "near": [0, 0, 5000]}})) } // KiCad drops their junctions with them
    if has(&["label", "global_label", "hierarchical_label"]) { ops.push(json!({"delete": {"kind": "label", "text": "*"}})) }
    if has(&["junction"]) { ops.push(json!({"delete": {"kind": "junction", "near": [0, 0, 5000]}})) }
    if has(&["no_connect"]) { ops.push(json!({"delete": {"kind": "no_connect", "near": [0, 0, 5000]}})) }
    let ids: Vec<String> = forms.iter().filter(|f| ["rectangle", "polyline", "text", "text_box", "circle", "arc"].contains(&f.name())).map(|f| f.attr("uuid").to_string()).filter(|u| !u.is_empty()).collect();
    if !ids.is_empty() { ops.push(json!({"delete": ids})) }
    for o in &mut ops { o["optional"] = json!(true) }
    ops
}

