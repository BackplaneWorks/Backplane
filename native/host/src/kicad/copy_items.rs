//! `copy_items` MCP tool: copy KiCad PCB items (segments, arcs, vias, Edge.Cuts graphics, zones)
//! from one `.kicad_pcb` to another with an exact 2x3 affine transform, net remapping, region/UUID
//! filtering and exclusion, fresh UUIDs, and dry-run preview.
use super::sexpr::{forms, parse, Sx};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, path::Path};

const SUPPORTED_TYPES: &[&str] = &[
    "segment", "arc", "via", "gr_line", "gr_arc", "gr_circle", "gr_rect", "gr_poly", "zone",
];

#[derive(Clone, Copy, Debug)]
pub struct Affine {
    /// x' = a*x + b*y + tx, y' = c*x + d*y + ty
    pub a: f64, pub b: f64, pub tx: f64,
    pub c: f64, pub d: f64, pub ty: f64,
}

impl Default for Affine {
    fn default() -> Self { Self { a: 1.0, b: 0.0, tx: 0.0, c: 0.0, d: 1.0, ty: 0.0 } }
}

impl Affine {
    pub fn apply(self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.b * y + self.tx, self.c * x + self.d * y + self.ty)
    }

    pub fn from_json(v: Option<&Value>) -> Result<Self, String> {
        let Some(v) = v else { return Ok(Self::default()) };
        if v.is_null() { return Ok(Self::default()) }
        if let Some(arr) = v.get("matrix").and_then(Value::as_array) {
            if arr.len() != 6 { return Err("transform.matrix must have 6 numbers [a, b, tx, c, d, ty]".into()) }
            let n = |i: usize| arr[i].as_f64().ok_or_else(|| format!("transform.matrix[{i}] must be a number"));
            return Ok(Self { a: n(0)?, b: n(1)?, tx: n(2)?, c: n(3)?, d: n(4)?, ty: n(5)? });
        }
        let ox = v.get("origin").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_f64).unwrap_or(0.0);
        let oy = v.get("origin").and_then(Value::as_array).and_then(|a| a.get(1)).and_then(Value::as_f64).unwrap_or(0.0);
        let dx = v.get("translate").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_f64).unwrap_or(0.0);
        let dy = v.get("translate").and_then(Value::as_array).and_then(|a| a.get(1)).and_then(Value::as_f64).unwrap_or(0.0);
        let mx = if v.get("mirror_x").and_then(Value::as_bool).unwrap_or(false) { -1.0 } else { 1.0 };
        let my = if v.get("mirror_y").and_then(Value::as_bool).unwrap_or(false) { -1.0 } else { 1.0 };
        let deg = v.get("rotate_deg").and_then(Value::as_f64).unwrap_or(0.0);
        let rad = deg.to_radians();
        let (cos, sin) = (rad.cos(), rad.sin());
        // Apply mirror around origin, then rotate, then translate:
        // p1 = (mx*(x-ox), my*(y-oy))
        // p2 = (cos*p1.x - sin*p1.y, sin*p1.x + cos*p1.y) + (ox + dx, oy + dy)
        let a = cos * mx;
        let b = -sin * my;
        let c = sin * mx;
        let d = cos * my;
        let tx = ox + dx - a * ox - b * oy;
        let ty = oy + dy - c * ox - d * oy;
        Ok(Self { a, b, tx, c, d, ty })
    }
}

fn num(s: &str) -> f64 { s.trim().parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(0.0) }
fn fmt_mm(v: f64) -> String {
    let v = if v.abs() < 1e-9 { 0.0 } else { v };
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.into() }
}
fn round4(v: f64) -> f64 { (v * 10_000.0).round() / 10_000.0 }

fn fresh_uuid() -> String {
    use sha2::{Digest, Sha256};
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut h = Sha256::new();
    h.update(ns.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(seq.to_le_bytes());
    let d = h.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&d[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).to_string()
}

/// Parse `(net <id> "<name>")` declarations at top level of a `.kicad_pcb`.
fn parse_net_table(top: &[&[u8]]) -> (HashMap<i64, String>, HashMap<String, i64>) {
    let mut id_to_name = HashMap::new();
    let mut name_to_id = HashMap::new();
    for f in top {
        let sx = parse(f);
        if sx.name() == "net" {
            if let Ok(id) = sx.arg(0).parse::<i64>() {
                let name = sx.arg(1).to_string();
                id_to_name.insert(id, name.clone());
                name_to_id.insert(name, id);
            }
        }
    }
    (id_to_name, name_to_id)
}

fn item_layers(sx: &Sx) -> Vec<String> {
    let mut out = Vec::new();
    let single = sx.attr("layer");
    if !single.is_empty() { out.push(single.to_string()); }
    let ls = sx.get("layers");
    if !matches!(ls, Sx::End) {
        for a in ls.args() {
            let t = a.text();
            if !t.is_empty() { out.push(t.to_string()); }
        }
    }
    out
}

fn item_uuid(sx: &Sx) -> String {
    let u = sx.attr("uuid");
    if !u.is_empty() { return u.to_string() }
    sx.attr("tstamp").to_string()
}

fn item_net_id(sx: &Sx) -> Option<i64> {
    let n = sx.attr("net");
    if n.is_empty() { None } else { n.parse::<i64>().ok() }
}

fn collect_points(sx: &Sx, out: &mut Vec<(f64, f64)>) {
    match sx.name() {
        "start" | "end" | "mid" | "center" | "at" | "xy" => {
            if sx.args().len() >= 2 {
                out.push((num(sx.arg(0)), num(sx.arg(1))));
            }
        }
        _ => {
            for c in sx.args() {
                if !c.name().is_empty() { collect_points(c, out); }
            }
        }
    }
}

fn bbox_of_pts(pts: &[(f64, f64)]) -> Option<[f64; 4]> {
    if pts.is_empty() { return None }
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &(x, y) in pts { x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y); }
    Some([x0, y0, x1, y1])
}

fn parse_region(v: Option<&Value>) -> Option<[f64; 4]> {
    let arr = v?.as_array()?;
    if arr.len() != 4 { return None }
    let (x0, y0, x1, y1) = (arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?, arr[3].as_f64()?);
    Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
}

fn bbox_intersects(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

fn bbox_inside(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] >= b[0] && a[2] <= b[2] && a[1] >= b[1] && a[3] <= b[3]
}

/// Rewrite a single top-level S-expression item with transformed coordinates, remapped net, and fresh UUID.
fn rewrite_form(
    raw: &str,
    tf: Affine,
    new_net_id: Option<i64>,
    new_net_name: Option<&str>,
    new_uuid: &str,
) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + 64);
    let mut i = 0usize;
    let n = bytes.len();

    fn skip_ws(b: &[u8], mut i: usize) -> usize {
        while i < b.len() && b[i].is_ascii_whitespace() { i += 1; }
        i
    }
    fn read_atom(b: &[u8], i: usize) -> (&str, usize) {
        if i >= b.len() { return ("", i) }
        if b[i] == b'"' {
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == b'\\' && j + 1 < b.len() { j += 2; continue }
                if b[j] == b'"' { j += 1; break }
                j += 1;
            }
            return (std::str::from_utf8(&b[i..j]).unwrap_or(""), j);
        }
        let mut j = i;
        while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'(' && b[j] != b')' { j += 1; }
        (std::str::from_utf8(&b[i..j]).unwrap_or(""), j)
    }

    while i < n {
        if bytes[i] == b'"' {
            let (s, j) = read_atom(bytes, i);
            out.push_str(s);
            i = j;
            continue;
        }
        if bytes[i] == b'(' {
            let j0 = skip_ws(bytes, i + 1);
            let (kw, j1) = read_atom(bytes, j0);
            if matches!(kw, "start" | "end" | "mid" | "center" | "at" | "xy") {
                let x0 = skip_ws(bytes, j1);
                let (xs, x1) = read_atom(bytes, x0);
                let y0 = skip_ws(bytes, x1);
                let (ys, y1) = read_atom(bytes, y0);
                if let (Ok(x), Ok(y)) = (xs.parse::<f64>(), ys.parse::<f64>()) {
                    let (nx, ny) = tf.apply(x, y);
                    out.push('(');
                    out.push_str(kw);
                    out.push(' ');
                    out.push_str(&fmt_mm(nx));
                    out.push(' ');
                    out.push_str(&fmt_mm(ny));
                    i = y1;
                    continue;
                }
            } else if kw == "net" {
                if let Some(nid) = new_net_id {
                    let v0 = skip_ws(bytes, j1);
                    let (old_id, v1) = read_atom(bytes, v0);
                    let v2 = skip_ws(bytes, v1);
                    if old_id.parse::<i64>().is_ok() && v2 < n && bytes[v2] == b')' {
                        out.push_str(&format!("(net {nid})"));
                        i = v2 + 1;
                        continue;
                    }
                }
            } else if kw == "net_name" {
                if let Some(nname) = new_net_name {
                    let v0 = skip_ws(bytes, j1);
                    let (_, v1) = read_atom(bytes, v0);
                    let v2 = skip_ws(bytes, v1);
                    if v2 < n && bytes[v2] == b')' {
                        let esc = nname.replace('\\', "\\\\").replace('"', "\\\"");
                        out.push_str(&format!("(net_name \"{esc}\")"));
                        i = v2 + 1;
                        continue;
                    }
                }
            } else if matches!(kw, "uuid" | "tstamp") {
                let v0 = skip_ws(bytes, j1);
                let (_, v1) = read_atom(bytes, v0);
                let v2 = skip_ws(bytes, v1);
                if v2 < n && bytes[v2] == b')' {
                    out.push_str(&format!("({kw} \"{new_uuid}\")"));
                    i = v2 + 1;
                    continue;
                }
            }
        }
        // Copy single UTF-8 char
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn run(from_bytes: &[u8], to_bytes: &[u8], args: &Value) -> Result<(Vec<u8>, Value), String> {
    let Some(from_forms) = forms(from_bytes) else { return Err("from_board is incomplete or has unbalanced parentheses".into()) };
    let Some(to_forms) = forms(to_bytes) else { return Err("to_board is incomplete or has unbalanced parentheses".into()) };
    let tf = Affine::from_json(args.get("transform"))?;

    let (from_id_to_name, _) = parse_net_table(&from_forms);
    let (_, to_name_to_id) = parse_net_table(&to_forms);

    // Parse net_map: source net name -> dest net name (validated against to_board)
    let mut net_map: HashMap<String, (i64, String)> = HashMap::new();
    if let Some(obj) = args.get("net_map").and_then(Value::as_object) {
        for (src_name, dst_val) in obj {
            let dst_name = dst_val.as_str().ok_or_else(|| format!("net_map[{src_name}] must be a string"))?;
            let dst_id = if dst_name.is_empty() {
                0
            } else {
                *to_name_to_id.get(dst_name).ok_or_else(|| format!("target net \"{dst_name}\" not found in to_board"))?
            };
            net_map.insert(src_name.clone(), (dst_id, dst_name.to_string()));
        }
    }

    let filter = args.get("filter");
    let f_layers: Option<HashSet<String>> = filter.and_then(|f| f.get("layers")).and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect());
    let f_nets: Option<HashSet<String>> = filter.and_then(|f| f.get("nets")).and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect());
    let f_types: Option<HashSet<String>> = filter.and_then(|f| f.get("item_types")).and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect());
    let f_uuids: Option<HashSet<String>> = filter.and_then(|f| f.get("uuids")).and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect());
    let f_region = parse_region(filter.and_then(|f| f.get("region")));

    let exclude = args.get("exclude");
    let ex_uuids: HashSet<String> = exclude.and_then(|e| e.get("uuids")).and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    let ex_region = parse_region(exclude.and_then(|e| e.get("region")));

    let dry_run = args.get("dry_run").and_then(Value::as_bool).unwrap_or(false);

    let mut created_uuids = Vec::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut all_out_pts: Vec<(f64, f64)> = Vec::new();
    let mut snippets: Vec<String> = Vec::new();

    for f in &from_forms {
        let sx = parse(f);
        let kind = sx.name();
        if !SUPPORTED_TYPES.contains(&kind) { continue }
        if let Some(ref ts) = f_types { if !ts.contains(kind) { continue } }

        let u = item_uuid(&sx);
        if let Some(ref us) = f_uuids { if u.is_empty() || !us.contains(&u) { continue } }
        if !u.is_empty() && ex_uuids.contains(&u) { continue }

        if let Some(ref ls) = f_layers {
            let il = item_layers(&sx);
            if !il.iter().any(|l| ls.contains(l)) { continue }
        }

        let src_net_id = item_net_id(&sx);
        let src_net_name = src_net_id.and_then(|id| from_id_to_name.get(&id).cloned()).unwrap_or_default();
        if let Some(ref ns) = f_nets {
            if !ns.contains(&src_net_name) { continue }
        }

        let mut pts = Vec::new();
        collect_points(&sx, &mut pts);
        if let Some(bb) = bbox_of_pts(&pts) {
            if let Some(reg) = f_region { if !bbox_intersects(bb, reg) { continue } }
            if let Some(ex) = ex_region { if bbox_inside(bb, ex) { continue } }
        }

        // Resolve destination net ID
        let (dst_net_id, dst_net_name) = if src_net_id.is_some() {
            if let Some((did, dname)) = net_map.get(&src_net_name) {
                (Some(*did), Some(dname.as_str()))
            } else if let Some(&did) = to_name_to_id.get(&src_net_name) {
                (Some(did), Some(src_net_name.as_str()))
            } else {
                (Some(0), Some(""))
            }
        } else {
            (None, None)
        };

        for (x, y) in pts { all_out_pts.push(tf.apply(x, y)); }
        let new_u = fresh_uuid();
        let raw_str = std::str::from_utf8(f).map_err(|_| "from_board contains non-UTF-8 bytes".to_string())?;
        let rewritten = rewrite_form(raw_str, tf, dst_net_id, dst_net_name, &new_u);
        snippets.push(format!("\t{rewritten}"));
        created_uuids.push(new_u);
        *counts.entry(kind.to_string()).or_insert(0) += 1;
    }

    let bbox = bbox_of_pts(&all_out_pts)
        .map(|b| json!([round4(b[0]), round4(b[1]), round4(b[2]), round4(b[3])]))
        .unwrap_or(Value::Null);

    let summary = json!({
        "dry_run": dry_run,
        "copied_count": created_uuids.len(),
        "counts": counts,
        "bbox": bbox,
        "created_uuids": created_uuids,
    });

    if dry_run || snippets.is_empty() {
        return Ok((to_bytes.to_vec(), summary));
    }

    let to_str = std::str::from_utf8(to_bytes).map_err(|_| "to_board contains non-UTF-8 bytes".to_string())?;
    let close_idx = to_str.rfind(')').ok_or_else(|| "to_board has no closing ')'".to_string())?;
    let mut out = String::with_capacity(to_str.len() + snippets.iter().map(|s| s.len() + 2).sum::<usize>());
    out.push_str(&to_str[..close_idx]);
    if !out.ends_with('\n') { out.push('\n'); }
    for s in &snippets {
        out.push_str(s);
        out.push('\n');
    }
    out.push_str(&to_str[close_idx..]);
    let out_bytes = out.into_bytes();
    if forms(&out_bytes).is_none() {
        return Err("internal check failed: resulting board has unbalanced parentheses".into());
    }
    Ok((out_bytes, summary))
}

pub fn def() -> Value {
    json!({
        "name": "copy_items",
        "description": "Copy KiCad PCB items (segment, arc, via, gr_line, gr_arc, gr_circle, gr_rect, gr_poly, zone) from one .kicad_pcb to another with an exact 2x3 affine transform (or rotate/mirror/translate), net remapping, region/UUID filters and exclusions, fresh UUIDs, and optional dry_run preview.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "from_board": { "type": "string", "description": "Source .kicad_pcb path" },
                "to_board": { "type": "string", "description": "Destination .kicad_pcb path" },
                "filter": {
                    "type": "object",
                    "properties": {
                        "layers": { "type": "array", "items": { "type": "string" } },
                        "nets": { "type": "array", "items": { "type": "string" } },
                        "item_types": { "type": "array", "items": { "type": "string" } },
                        "region": { "type": "array", "items": { "type": "number" }, "description": "[x0, y0, x1, y1] in mm" },
                        "uuids": { "type": "array", "items": { "type": "string" } }
                    }
                },
                "exclude": {
                    "type": "object",
                    "properties": {
                        "region": { "type": "array", "items": { "type": "number" }, "description": "[x0, y0, x1, y1] in mm" },
                        "uuids": { "type": "array", "items": { "type": "string" } }
                    }
                },
                "transform": {
                    "type": "object",
                    "properties": {
                        "matrix": { "type": "array", "items": { "type": "number" }, "description": "6-element affine [a, b, tx, c, d, ty]: x'=a*x+b*y+tx, y'=c*x+d*y+ty" },
                        "origin": { "type": "array", "items": { "type": "number" } },
                        "rotate_deg": { "type": "number" },
                        "mirror_x": { "type": "boolean" },
                        "mirror_y": { "type": "boolean" },
                        "translate": { "type": "array", "items": { "type": "number" } }
                    }
                },
                "net_map": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Map source net name -> destination net name" },
                "dry_run": { "type": "boolean", "description": "Preview counts and bbox without writing to_board" }
            },
            "required": ["from_board", "to_board"]
        }
    })
}

pub fn call(cwd: &str, a: &Value) -> (bool, Value) {
    let resolve = |k: &str| -> Result<std::path::PathBuf, String> {
        let raw = a.get(k).and_then(Value::as_str).unwrap_or("").trim();
        if raw.is_empty() { return Err(format!("{k} is required")) }
        let p = Path::new(raw);
        Ok(if p.is_absolute() || cwd.is_empty() { p.to_path_buf() } else { Path::new(cwd).join(p) })
    };
    let (from_p, to_p) = match (resolve("from_board"), resolve("to_board")) {
        (Ok(f), Ok(t)) => (f, t),
        (Err(e), _) | (_, Err(e)) => return (false, json!({"error": e})),
    };
    let from_bytes = match std::fs::read(&from_p) {
        Ok(b) => b,
        Err(e) => return (false, json!({"error": format!("could not read {}: {e}", from_p.display())})),
    };
    let to_bytes = match std::fs::read(&to_p) {
        Ok(b) => b,
        Err(e) => return (false, json!({"error": format!("could not read {}: {e}", to_p.display())})),
    };
    match run(&from_bytes, &to_bytes, a) {
        Ok((out_bytes, mut info)) => {
            let dry = info["dry_run"].as_bool().unwrap_or(false);
            let copied = info["copied_count"].as_u64().unwrap_or(0);
            if !dry && copied > 0 {
                let tmp = to_p.with_extension(format!("kicad_pcb.tmp.{}", std::process::id()));
                if let Err(e) = std::fs::write(&tmp, &out_bytes).and_then(|_| std::fs::rename(&tmp, &to_p)) {
                    let _ = std::fs::remove_file(&tmp);
                    return (false, json!({"error": format!("could not write {}: {e}", to_p.display())}));
                }
            }
            info["from_board"] = json!(from_p.to_string_lossy());
            info["to_board"] = json!(to_p.to_string_lossy());
            (true, info)
        }
        Err(e) => (false, json!({"error": e})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_transform_net_remap_and_exclude_region_within_1um() {
        // Exact REV4-style affine: X = 66.9 + (ya - 100), Y = 142.32 + (xa - 91.37)
        // => a=0, b=1, tx=-33.1, c=1, d=0, ty=50.95
        let from = r#"(kicad_pcb (version 20260206)
            (net 0 "")
            (net 1 "RFTX1")
            (net 2 "RFTX2")
            (segment (start 91.37 100.0) (end 101.37 110.0) (width 0.25) (layer "F.Cu") (net 1) (uuid "src-seg-1"))
            (via (at 95.37 104.0) (size 0.6) (drill 0.3) (layers "F.Cu" "B.Cu") (net 2) (uuid "src-via-1"))
            (gr_line (start 91.37 100.0) (end 91.37 120.0) (layer "Edge.Cuts") (uuid "src-edge-1"))
            (segment (start 10.0 10.0) (end 15.0 15.0) (width 0.25) (layer "F.Cu") (net 1) (uuid "src-tongue-excluded"))
        )"#;
        let to = r#"(kicad_pcb (version 20261031)
            (net 0 "")
            (net 14 "Net-(J1-Pad2)")
            (net 15 "Net-(J1-Pad3)")
        )"#;
        let args = json!({
            "transform": { "matrix": [0.0, 1.0, -33.1, 1.0, 0.0, 50.95] },
            "net_map": { "RFTX1": "Net-(J1-Pad2)", "RFTX2": "Net-(J1-Pad3)" },
            "exclude": { "region": [0.0, 0.0, 20.0, 20.0] },
        });
        let (out_bytes, info) = run(from.as_bytes(), to.as_bytes(), &args).unwrap();
        assert_eq!(info["copied_count"], 3, "tongue excluded: {info}");
        assert_eq!(info["counts"]["segment"], 1);
        assert_eq!(info["counts"]["via"], 1);
        assert_eq!(info["counts"]["gr_line"], 1);

        let out_str = std::str::from_utf8(&out_bytes).unwrap();
        assert!(!out_str.contains("src-seg-1"), "fresh UUID generated");
        assert!(out_str.contains("(net 14)"), "RFTX1 remapped to net 14: {out_str}");
        assert!(out_str.contains("(net 15)"), "RFTX2 remapped to net 15: {out_str}");

        // Verify transformed coordinates within 1 µm:
        // (91.37, 100.0) -> (66.9, 142.32); (101.37, 110.0) -> (76.9, 152.32)
        // (95.37, 104.0) -> (70.9, 146.32)
        let parsed = forms(&out_bytes).expect("balanced output");
        let seg = parsed.iter().map(|f| parse(f)).find(|s| s.name() == "segment").expect("copied segment");
        let st = seg.get("start");
        assert!((num(st.arg(0)) - 66.9).abs() < 0.001);
        assert!((num(st.arg(1)) - 142.32).abs() < 0.001);
        let en = seg.get("end");
        assert!((num(en.arg(0)) - 76.9).abs() < 0.001);
        assert!((num(en.arg(1)) - 152.32).abs() < 0.001);
        let via = parsed.iter().map(|f| parse(f)).find(|s| s.name() == "via").expect("copied via");
        let vat = via.get("at");
        assert!((num(vat.arg(0)) - 70.9).abs() < 0.001);
        assert!((num(vat.arg(1)) - 146.32).abs() < 0.001);

        // dry_run leaves destination untouched
        let mut dry_args = args.clone();
        dry_args["dry_run"] = json!(true);
        let (dry_bytes, dry_info) = run(from.as_bytes(), to.as_bytes(), &dry_args).unwrap();
        assert_eq!(dry_bytes, to.as_bytes());
        assert_eq!(dry_info["copied_count"], 3);
    }
}
