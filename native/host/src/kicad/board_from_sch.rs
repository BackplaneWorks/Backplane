//! `board_from_schematic` MCP tool: generates a valid KiCad `.kicad_pcb` directly from a
//! `.kicad_sch` via `kicad-cli sch export netlist --format kicadsexpr`, resolving footprints
//! from local `*.pretty` libraries and bundled KiCad footprint libraries, binding pad nets,
//! and laying out footprints in a clean non-overlapping grid with optional `Edge.Cuts` outline.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Comp {
    pub reference: String,
    pub value: String,
    pub footprint: String,
}

#[derive(Clone, Debug)]
pub struct Net {
    pub code: u32,
    pub name: String,
    pub nodes: Vec<(String, String)>, // (ref, pin)
}

#[derive(Clone, Debug, Default)]
pub struct Netlist {
    pub comps: Vec<Comp>,
    pub nets: Vec<Net>,
}

/// Parse a KiCad S-expression netlist (`kicad-cli sch export netlist --format kicadsexpr`).
pub fn parse_netlist(bytes: &[u8]) -> Result<Netlist, String> {
    use super::sexpr::{forms, parse};
    if forms(bytes).is_none() { return Err("invalid netlist S-expression".to_string()) }
    let root = parse(bytes);
    let mut out = Netlist::default();

    for c in root.get("components").all("comp") {
        let reference = c.attr("ref").to_string();
        if reference.is_empty() { continue }
        let value = c.attr("value").to_string();
        let footprint = c.attr("footprint").to_string();
        out.comps.push(Comp { reference, value, footprint });
    }
    for n in root.get("nets").all("net") {
        let code: u32 = n.attr("code").parse().unwrap_or(0);
        let name = n.attr("name").to_string();
        let mut nodes = Vec::new();
        for nd in n.all("node") {
            let r = nd.attr("ref").to_string();
            let p = nd.attr("pin").to_string();
            if !r.is_empty() && !p.is_empty() {
                nodes.push((r, p));
            }
        }
        out.nets.push(Net { code, name, nodes });
    }
    Ok(out)
}

/// Resolve `Lib:Footprint` to a `.kicad_mod` file in local `*.pretty` dirs or KiCad's footprint root.
pub fn resolve_footprint(fp_id: &str, sch_dir: &Path, kicad_fp_dir: Option<&Path>) -> Option<PathBuf> {
    let (lib, name) = fp_id.split_once(':')?;
    let filename = format!("{name}.kicad_mod");
    // 1. Local `<sch_dir>/<lib>.pretty/<name>.kicad_mod`
    let local_exact = sch_dir.join(format!("{lib}.pretty")).join(&filename);
    if local_exact.is_file() { return Some(local_exact) }
    // 2. Any local `<sch_dir>/*.pretty/<name>.kicad_mod`
    if let Ok(rd) = std::fs::read_dir(sch_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("pretty")) {
                let cand = p.join(&filename);
                if cand.is_file() { return Some(cand) }
            }
        }
    }
    // 3. Bundled KiCad `<kicad_fp_dir>/<lib>.pretty/<name>.kicad_mod`
    if let Some(root) = kicad_fp_dir {
        let std_cand = root.join(format!("{lib}.pretty")).join(&filename);
        if std_cand.is_file() { return Some(std_cand) }
    }
    None
}

fn sexpr_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Convert a `.kicad_mod` template into a placed board `(footprint ...)` block with `(at x y)`,
/// Reference/Value properties updated, and `(net code "name")` bound onto each matching pad.
pub fn instantiate_footprint(
    mod_text: &str,
    comp: &Comp,
    x: f64,
    y: f64,
    pad_nets: &HashMap<String, (u32, String)>,
) -> String {
    let trimmed = mod_text.trim();
    // Strip outer `(footprint "<name>"` ... `)` and rebuild with canonical `Lib:Footprint` name.
    let inner_start = trimmed.find('\n').unwrap_or(trimmed.len());
    let inner_end = trimmed.rfind(')').unwrap_or(trimmed.len());
    let body = if inner_start < inner_end { &trimmed[inner_start..inner_end] } else { "" };

    let mut out = String::with_capacity(trimmed.len() + 512);
    out.push_str(&format!("\t(footprint \"{}\"\n", sexpr_escape(&comp.footprint)));
    out.push_str("\t\t(layer \"F.Cu\")\n");
    out.push_str(&format!("\t\t(at {:.4} {:.4})\n", x, y));

    let ref_esc = sexpr_escape(&comp.reference);
    let val_esc = sexpr_escape(&comp.value);

    // Stream line-by-line, updating Reference/Value, skipping existing top-level (layer ...)/(version ...)/(generator ...),
    // and injecting (net code "name") right inside each `(pad "<num>" ...)` line.
    for line in body.lines() {
        let lt = line.trim();
        if lt.starts_with("(version ") || lt.starts_with("(generator ") || lt.starts_with("(generator_version ") || lt.starts_with("(layer \"F.Cu\")") {
            continue;
        }
        let mut updated = line.to_string();
        if lt.starts_with("(property \"Reference\"") {
            updated = replace_second_quoted(&updated, &ref_esc);
        } else if lt.starts_with("(property \"Value\"") {
            updated = replace_second_quoted(&updated, &val_esc);
        } else if lt.starts_with("(fp_text reference ") {
            updated = updated.replace("REF**", &ref_esc);
        } else if lt.starts_with("(fp_text value ") {
            updated = replace_nth_quoted(&updated, 0, &val_esc);
        } else if lt.starts_with("(pad \"") {
            if let Some(pin) = first_quoted(lt) {
                if let Some((code, name)) = pad_nets.get(&pin) {
                    let net_clause = format!(" (net {} \"{}\")", code, sexpr_escape(name));
                    if let Some(pos) = updated.rfind(')') {
                        if !updated.contains("(net ") {
                            updated.insert_str(pos, &net_clause);
                        }
                    } else {
                        updated.push_str(&net_clause);
                    }
                }
            }
        }
        out.push('\t');
        out.push_str(&updated);
        out.push('\n');
    }
    out.push_str("\t)\n");
    out
}

fn first_quoted(s: &str) -> Option<String> {
    let a = s.find('"')? + 1;
    let b = s[a..].find('"')? + a;
    Some(s[a..b].to_string())
}

fn replace_second_quoted(s: &str, replacement: &str) -> String {
    replace_nth_quoted(s, 1, replacement)
}

fn replace_nth_quoted(s: &str, n: usize, replacement: &str) -> String {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut count = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' { i += 2; continue }
                if bytes[i] == b'"' { break }
                i += 1;
            }
            if count == n && i < bytes.len() {
                let mut r = String::with_capacity(s.len() + replacement.len());
                r.push_str(&s[..start]);
                r.push_str(replacement);
                r.push_str(&s[i..]);
                return r;
            }
            count += 1;
        }
        i += 1;
    }
    s.to_string()
}

/// Build a complete KiCad `.kicad_pcb` S-expression from a parsed `Netlist` and footprint resolver.
pub fn build_pcb_sexpr(
    nl: &Netlist,
    layers: u8,
    outline_mm: Option<(f64, f64)>,
    mut load_mod: impl FnMut(&str) -> Option<String>,
) -> (String, usize, Vec<String>) {
    let mut out = String::with_capacity(64 * 1024);
    out.push_str("(kicad_pcb\n");
    out.push_str("\t(version 20241229)\n");
    out.push_str("\t(generator \"backplane\")\n");
    out.push_str("\t(generator_version \"1.0\")\n");
    out.push_str("\t(general\n\t\t(thickness 1.6)\n\t\t(legacy_teardrops no)\n\t)\n");
    out.push_str("\t(paper \"A4\")\n");
    out.push_str("\t(layers\n");
    out.push_str("\t\t(0 \"F.Cu\" signal)\n");
    if layers >= 4 {
        out.push_str("\t\t(1 \"In1.Cu\" signal)\n");
        out.push_str("\t\t(2 \"In2.Cu\" signal)\n");
    }
    out.push_str("\t\t(31 \"B.Cu\" signal)\n");
    out.push_str("\t\t(36 \"B.SilkS\" user \"B.Silkscreen\")\n");
    out.push_str("\t\t(37 \"F.SilkS\" user \"F.Silkscreen\")\n");
    out.push_str("\t\t(38 \"B.Mask\" user)\n");
    out.push_str("\t\t(39 \"F.Mask\" user)\n");
    out.push_str("\t\t(44 \"Edge.Cuts\" user)\n");
    out.push_str("\t\t(46 \"B.CrtYd\" user \"B.Courtyard\")\n");
    out.push_str("\t\t(47 \"F.CrtYd\" user \"F.Courtyard\")\n");
    out.push_str("\t\t(48 \"B.Fab\" user)\n");
    out.push_str("\t\t(49 \"F.Fab\" user)\n");
    out.push_str("\t)\n");
    out.push_str("\t(setup\n\t\t(pad_to_mask_clearance 0)\n\t)\n");
    out.push_str("\t(net 0 \"\")\n");

    // Map (ref -> (pin -> (code, name)))
    let mut by_ref: HashMap<String, HashMap<String, (u32, String)>> = HashMap::new();
    for net in &nl.nets {
        if net.code == 0 { continue }
        out.push_str(&format!("\t(net {} \"{}\")\n", net.code, sexpr_escape(&net.name)));
        for (r, p) in &net.nodes {
            by_ref.entry(r.clone()).or_default().insert(p.clone(), (net.code, net.name.clone()));
        }
    }

    if let Some((w, h)) = outline_mm {
        let (x0, y0, x1, y1) = (100.0, 100.0, 100.0 + w, 100.0 + h);
        out.push_str(&format!(
            "\t(gr_rect (start {:.4} {:.4}) (end {:.4} {:.4}) (stroke (width 0.05) (type default)) (fill none) (layer \"Edge.Cuts\"))\n",
            x0, y0, x1, y1
        ));
    }

    let cols = ((nl.comps.len() as f64).sqrt().ceil() as usize).max(1);
    let pitch = 6.0;
    let mut placed = 0usize;
    let mut missing = Vec::new();
    for (idx, comp) in nl.comps.iter().enumerate() {
        if comp.footprint.is_empty() {
            missing.push(format!("{}: <no footprint assigned>", comp.reference));
            continue;
        }
        let Some(mod_text) = load_mod(&comp.footprint) else {
            missing.push(format!("{}: {}", comp.reference, comp.footprint));
            continue;
        };
        let col = idx % cols;
        let row = idx / cols;
        let x = 100.0 + (col as f64) * pitch;
        let y = 100.0 + (row as f64) * pitch;
        let empty = HashMap::new();
        let pad_nets = by_ref.get(&comp.reference).unwrap_or(&empty);
        out.push_str(&instantiate_footprint(&mod_text, comp, x, y, pad_nets));
        placed += 1;
    }

    out.push_str(")\n");
    (out, placed, missing)
}

fn resolve_path(cwd: &str, raw: &str) -> PathBuf {
    let p = Path::new(raw.trim());
    if p.is_absolute() || cwd.is_empty() { p.to_path_buf() } else { Path::new(cwd).join(p) }
}

pub fn def() -> Value {
    json!({
        "name": "board_from_schematic",
        "description": "Generate a KiCad .kicad_pcb directly from a .kicad_sch via kicad-cli netlist export: resolves footprints from local *.pretty and bundled KiCad libraries, binds all pad nets, arranges footprints on a clean grid, and optionally draws an Edge.Cuts outline rectangle.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "schematic": { "type": "string", "description": "Path to the .kicad_sch file" },
                "board": { "type": "string", "description": "Optional output .kicad_pcb path (defaults to <schematic_stem>.kicad_pcb)" },
                "layers": { "type": "integer", "description": "Copper layer count: 2 or 4 (default 4)" },
                "outline_mm": { "type": "array", "items": { "type": "number" }, "description": "Optional [width_mm, height_mm] Edge.Cuts rectangle starting at (100, 100)" }
            },
            "required": ["schematic"]
        }
    })
}

pub async fn call(hub: &std::sync::Arc<crate::hub::Hub>, cwd: &str, a: &Value) -> (bool, Value) {
    let raw_sch = a.get("schematic").and_then(Value::as_str).unwrap_or("").trim();
    if raw_sch.is_empty() { return (false, json!({"error": "schematic path is required"})) }
    let sch_path = resolve_path(cwd, raw_sch);
    if !sch_path.is_file() { return (false, json!({"error": format!("schematic not found: {}", sch_path.display())})) }
    let board_path = match a.get("board").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        Some(b) => resolve_path(cwd, b),
        None => sch_path.with_extension("kicad_pcb"),
    };
    let layers = a.get("layers").and_then(Value::as_u64).map(|n| if n <= 2 { 2u8 } else { 4u8 }).unwrap_or(4);
    let outline_mm = a.get("outline_mm").and_then(Value::as_array).and_then(|arr| {
        if arr.len() >= 2 { Some((arr[0].as_f64()?, arr[1].as_f64()?)) } else { None }
    });

    let env = super::ipc::runtime(hub).await;
    if env.cli.is_empty() { return (false, json!({"error": "no kicad-cli runtime configured"})) }
    let cli = env.cli.clone();
    let kicad_fp_dir = Path::new(&env.root).join("share").join("kicad").join("footprints");

    let res = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let tmp_dir = crate::plat::tmp::dir("bp-net");
        let tmp_net = tmp_dir.join("netlist.net");
        let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Local, &cli);
        cmd.args(["sch", "export", "netlist", "--format", "kicadsexpr", "-o"]).arg(&tmp_net).arg(&sch_path);
        let out = cmd.output().map_err(|e| format!("could not run kicad-cli: {e}"))?;
        let net_bytes = std::fs::read(&tmp_net);
        let net_bytes = net_bytes.map_err(|_| {
            format!("kicad-cli sch export netlist failed (exit {:?}): {}", out.status.code(), String::from_utf8_lossy(&out.stderr).trim())
        })?;
        let nl = parse_netlist(&net_bytes)?;
        let sch_dir = sch_path.parent().unwrap_or_else(|| Path::new("."));
        let fp_root = kicad_fp_dir.is_dir().then_some(kicad_fp_dir.as_path());
        let (pcb_text, placed, missing) = build_pcb_sexpr(&nl, layers, outline_mm, |fp_id| {
            let p = resolve_footprint(fp_id, sch_dir, fp_root)?;
            std::fs::read_to_string(p).ok()
        });
        if let Some(parent) = board_path.parent() { let _ = std::fs::create_dir_all(parent); }
        std::fs::write(&board_path, pcb_text.as_bytes()).map_err(|e| format!("could not write {}: {e}", board_path.display()))?;
        Ok(json!({
            "board": board_path.to_string_lossy(),
            "footprints_placed": placed,
            "components_total": nl.comps.len(),
            "nets_count": nl.nets.len(),
            "missing_footprints": missing,
            "layers": layers,
        }))
    }).await;

    match res {
        Ok(Ok(v)) => (true, v),
        Ok(Err(e)) => (false, json!({"error": e})),
        Err(e) => (false, json!({"error": format!("board_from_schematic task failed: {e}")})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_netlist_and_emit_valid_pcb() {
        let net_sexpr = br#"(export (version "E")
          (components
            (comp (ref "R1") (value "10k") (footprint "Resistor_SMD:R_0603"))
            (comp (ref "C1") (value "100nF") (footprint "Capacitor_SMD:C_0603"))
          )
          (nets
            (net (code "1") (name "GND") (node (ref "R1") (pin "2")) (node (ref "C1") (pin "2")))
            (net (code "2") (name "+3V3") (node (ref "R1") (pin "1")) (node (ref "C1") (pin "1")))
          )
        )"#;
        let nl = parse_netlist(net_sexpr).unwrap();
        assert_eq!(nl.comps.len(), 2);
        assert_eq!(nl.nets.len(), 2);

        let r_mod = "(footprint \"R_0603\"\n\t(layer \"F.Cu\")\n\t(property \"Reference\" \"REF**\")\n\t(property \"Value\" \"R_0603\")\n\t(pad \"1\" smd roundrect (at -0.8 0) (size 0.8 0.9) (layers \"F.Cu\"))\n\t(pad \"2\" smd roundrect (at 0.8 0) (size 0.8 0.9) (layers \"F.Cu\"))\n)\n";
        let (pcb, placed, missing) = build_pcb_sexpr(&nl, 4, Some((25.4, 25.4)), |_| Some(r_mod.to_string()));
        assert_eq!(placed, 2);
        assert!(missing.is_empty());
        assert!(pcb.contains("(net 1 \"GND\")"));
        assert!(pcb.contains("(net 2 \"+3V3\")"));
        assert!(pcb.contains("(property \"Reference\" \"R1\")"));
        assert!(pcb.contains("(property \"Value\" \"10k\")"));
        assert!(pcb.contains("(pad \"1\" smd roundrect (at -0.8 0) (size 0.8 0.9) (layers \"F.Cu\") (net 2 \"+3V3\"))"));
        assert!(pcb.contains("(gr_rect (start 100.0000 100.0000) (end 125.4000 125.4000)"));
        // Balanced S-expression check
        assert!(super::super::sexpr::forms(pcb.as_bytes()).is_some(), "emitted PCB must be valid S-expr");
    }
}
