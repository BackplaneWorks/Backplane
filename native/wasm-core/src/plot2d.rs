//! Pure single-threaded 2D plot generator and PCB facts extractor for wasm32-unknown-unknown.
//! Emits the exact delta-coded LEB128/zigzag chunk encoding consumed by `web/src/viewers/cbor.ts`
//! and `web/src/viewers/plot2d.ts`, using Backplane's real `bp-kicad-core` parsers.

use crate::ae_theme;
use crate::board::{self, Info, Item, Prim, Pt};
use crate::drawings;
use crate::fl;
use crate::schematic;
use crate::sexpr;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Convert millimetres to micrometres (two's complement u32 matching `plotgen::um`).
pub fn um(x: f32) -> u32 {
    if x < 0.0 {
        0u32.wrapping_sub(fl::to_u32(fl::round((-x) * 1000.0)))
    } else {
        fl::to_u32(fl::round(x * 1000.0))
    }
}

fn zig(d: u32) -> u32 {
    (d << 1) ^ 0u32.wrapping_sub(d >> 31)
}

fn push_varint(out: &mut Vec<u8>, mut v: u32) {
    loop {
        if v < 128 {
            out.push(v as u8);
            break;
        }
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
}

fn rank_of(layer: u32, mode: u32, width: u32, kh: u32) -> u32 {
    (layer << 27) | (mode << 25) | (width.min(2_097_151) << 4) | (kh & 15)
}

fn fnv(s: &str, mut h: u32) -> u32 {
    for c in s.chars() {
        h = (h ^ c as u32).wrapping_mul(16_777_619);
    }
    h
}

struct Piece {
    rank: u32,
    kh: u32,
    n: u32,
    ints: Vec<u32>,
    info: Info,
}

fn ints(ps: &[Pt], closed: bool) -> (u32, Vec<u32>) {
    let n = ps.len() + (closed && !ps.is_empty()) as usize;
    let mut v = Vec::with_capacity(n * 2);
    for p in ps {
        v.push(um(p.x));
        v.push(um(p.y));
    }
    if closed {
        if let Some(p) = ps.first() {
            v.push(um(p.x));
            v.push(um(p.y));
        }
    }
    (n as u32, v)
}

fn ring(c: Pt, r: f32) -> Vec<Pt> {
    let segs = if r <= 1.0 {
        32u32
    } else {
        let cos_a = (1.0 - (0.005 / r).min(0.5)).clamp(-1.0, 1.0);
        ((fl::PI / cos_a.acos()).ceil() as u32).clamp(32, 128)
    };
    (0..=segs)
        .map(|i| {
            let a = (i as f32 / segs as f32) * (2.0 * fl::PI);
            Pt {
                x: c.x + r * fl::cos(a),
                y: c.y + r * fl::sin(a),
            }
        })
        .collect()
}

fn piece(p: Prim, layer: u32, kh: u32, info: Info) -> Piece {
    let (mode, width, (n, xs)) = match p {
        Prim::Seg { a, b, w } => (1, um(w), ints(&[a, b], false)),
        Prim::Line { ps, w } => (1, um(w), ints(&ps, false)),
        Prim::Circ { c, r, fill: true, .. } => (2, um(r * 2.0), ints(&[c], false)),
        Prim::Circ { c, r, w, fill: false } => (1, um(w), ints(&ring(c, r), false)),
        Prim::Poly { ps, fill: true, .. } => (0, 0, ints(&ps, false)),
        Prim::Poly { ps, w, fill: false } => (1, um(w), ints(&ps, true)),
        Prim::Tint { ps, color, alpha } => (0, board::tint_code(color, alpha), ints(&ps, false)),
    };
    Piece {
        rank: rank_of(layer, mode, width, kh),
        kh,
        n,
        ints: xs,
        info,
    }
}

#[derive(Clone, Copy)]
struct Bx {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Bx {
    fn empty() -> Self {
        Self {
            x0: i32::MAX,
            y0: i32::MAX,
            x1: i32::MIN,
            y1: i32::MIN,
        }
    }
    fn pt(&mut self, x: u32, y: u32) {
        let (x, y) = (x as i32, y as i32);
        self.x0 = self.x0.min(x);
        self.y0 = self.y0.min(y);
        self.x1 = self.x1.max(x);
        self.y1 = self.y1.max(y);
    }
    fn edge_pts(&mut self, ps: &[Pt], r: f32) {
        for p in ps {
            self.pt(um(p.x - r), um(p.y - r));
            self.pt(um(p.x + r), um(p.y + r));
        }
    }
    fn edge(&mut self, p: &Prim) {
        match p {
            Prim::Seg { a, b, .. } => self.edge_pts(&[*a, *b], 0.0),
            Prim::Line { ps, .. } | Prim::Poly { ps, .. } | Prim::Tint { ps, .. } => {
                self.edge_pts(ps, 0.0)
            }
            Prim::Circ { c, r, .. } => self.edge_pts(&[*c], *r),
        }
    }
    fn array(&self) -> [i32; 4] {
        if self.x0 > self.x1 {
            [0, 0, 0, 0]
        } else {
            [self.x0, self.y0, self.x1, self.y1]
        }
    }
}

/// Encode bytes as standard base64 (pure Rust, zero extra dependencies).
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_plot_json(
    kind: u32,
    items: Vec<Item>,
    thick: u32,
    light: bool,
    layer_names: &[&str],
) -> Value {
    let mut bb = Bx::empty();
    let mut eb = Bx::empty();
    let mut pieces: Vec<Piece> = Vec::with_capacity(items.len());
    let mut used_layers: BTreeSet<u32> = BTreeSet::new();

    for it in items {
        used_layers.insert(it.layer);
        if kind == 0 && it.layer == board::EDGE {
            eb.edge(&it.prim);
        }
        let kh = fnv(&it.key, 2_166_136_261);
        let pc = piece(it.prim, it.layer, kh, it.info);
        let pad = if ((pc.rank >> 25) & 3) == 0 {
            0i32
        } else {
            (((pc.rank >> 4) & 2_097_151) / 2) as i32
        };
        for pair in pc.ints.chunks_exact(2) {
            let x = pair[0] as i32;
            let y = pair[1] as i32;
            bb.x0 = bb.x0.min(x - pad);
            bb.y0 = bb.y0.min(y - pad);
            bb.x1 = bb.x1.max(x + pad);
            bb.y1 = bb.y1.max(y + pad);
        }
        pieces.push(pc);
    }

    pieces.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.kh.cmp(&b.kh)));

    let mut info_map: HashMap<String, u32> = HashMap::new();
    let mut infos: Vec<String> = vec![String::new()]; // index 0 = no info
    let mut chunks_json: Vec<Value> = Vec::new();

    let mut i = 0usize;
    while i < pieces.len() {
        let rank = pieces[i].rank;
        let mut j = i + 1;
        while j < pieces.len() && pieces[j].rank == rank {
            j += 1;
        }
        let layer = rank >> 27;
        let mode = (rank >> 25) & 3;
        let width = (rank >> 4) & 2_097_151;
        let (color, alpha) = if kind == 1 {
            ae_theme::schematic_look(light, layer)
        } else {
            ae_theme::board_look(light, layer)
        };

        let mut d: Vec<u8> = Vec::new();
        let mut px: u32 = 0;
        let mut py: u32 = 0;

        for pc in &pieces[i..j] {
            let info_id = if pc.info.is_empty() {
                0u32
            } else if let Some(&id) = info_map.get(pc.info.as_ref()) {
                id
            } else {
                let id = infos.len() as u32;
                let s = pc.info.to_string();
                info_map.insert(s.clone(), id);
                infos.push(s);
                id
            };
            push_varint(&mut d, info_id);
            if mode == 2 {
                if pc.ints.len() >= 2 {
                    let x = pc.ints[0];
                    let y = pc.ints[1];
                    push_varint(&mut d, zig(x.wrapping_sub(px)));
                    push_varint(&mut d, zig(y.wrapping_sub(py)));
                    px = x;
                    py = y;
                }
            } else {
                push_varint(&mut d, pc.n);
                for pair in pc.ints.chunks_exact(2) {
                    let x = pair[0];
                    let y = pair[1];
                    push_varint(&mut d, zig(x.wrapping_sub(px)));
                    push_varint(&mut d, zig(y.wrapping_sub(py)));
                    px = x;
                    py = y;
                }
            }
        }

        chunks_json.push(json!({
            "l": layer,
            "c": color,
            "a": alpha,
            "m": mode,
            "w": width,
            "d": base64_encode(&d),
        }));
        i = j;
    }

    let layers: Vec<Value> = used_layers
        .into_iter()
        .map(|l| {
            let name = layer_names
                .get(l as usize)
                .copied()
                .unwrap_or("Other");
            let (color, alpha) = if kind == 1 {
                ae_theme::schematic_look(light, l)
            } else {
                ae_theme::board_look(light, l)
            };
            json!({
                "id": l,
                "name": name,
                "color": format!("#{:06x}", color),
                "alpha": alpha,
            })
        })
        .collect();

    json!({
        "ok": true,
        "fam": if kind == 1 { "sch" } else { "pcb" },
        "box": bb.array(),
        "edge": eb.array(),
        "thick": thick,
        "chunks": chunks_json,
        "infos": infos,
        "layers": layers,
        "pieceCount": pieces.len(),
    })
}

const BOARD_LAYERS: &[&str] = &[
    "B.Fab", "B.CrtYd", "B.Paste", "B.SilkS", "B.Mask", "B.Cu",
    "In6.Cu", "In5.Cu", "In4.Cu", "In3.Cu", "In2.Cu", "In1.Cu",
    "F.Cu", "*.Cu", "F.Mask", "F.Paste", "F.SilkS", "F.CrtYd", "F.Fab",
    "Dwgs.User", "Cmts.User", "Margin", "Edge.Cuts", "via", "hole",
];

const SCH_LAYERS: &[&str] = &[
    "Page", "Sheet Fill", "Body Fill", "Sheet", "Graphic", "Note", "Body",
    "Pin", "Pin Name", "Pin Num", "Field", "Field Other", "Bus", "Bus Entry",
    "Wire", "No Connect", "Junction", "Label", "Global Label", "Hier Label",
    "Sheet Name", "Sheet File", "Sheet Pin", "DNP",
];

pub fn parse_pcb_plot(bytes: &[u8], light: bool) -> Value {
    let Some(forms) = sexpr::forms(bytes) else {
        return json!({ "ok": false, "error": "Unbalanced or incomplete .kicad_pcb S-expression" });
    };
    let nets = board::nets(&forms);
    let mut items: Vec<Item> = Vec::new();
    let mut thick: u32 = 1600;
    for (idx, f) in forms.iter().enumerate() {
        let sx = sexpr::parse(f);
        if sx.name() == "general" {
            let t = sx.get("thickness").f(0);
            if t > 0.0 {
                thick = um(t);
            }
        }
        board::form_named(&mut items, &sx, idx, board::hash(f, board::FNV), &nets);
    }
    build_plot_json(0, items, thick, light, BOARD_LAYERS)
}

pub fn parse_sch_plot(bytes: &[u8], light: bool, project: &[u8]) -> Value {
    let Some(forms) = sexpr::forms(bytes) else {
        return json!({ "ok": false, "error": "Unbalanced or incomplete .kicad_sch S-expression" });
    };
    let seq = |n: usize, f: &(dyn Fn(usize) -> Vec<Item> + Sync)| -> Vec<Vec<Item>> {
        (0..n).map(f).collect()
    };
    let order: Vec<u32> = (0..forms.len() as u32).collect();
    let settings = schematic::hops::Settings::from_project(project);
    let items = schematic::items_with_settings(&forms, &seq, &order, settings);
    build_plot_json(1, items, 0, light, SCH_LAYERS)
}

/// Extract structured PCB engineering summary (dimensions, stackup, footprints/BOM, nets, drills)
/// for the inspector UI and Browser AI tool calls.
pub fn board_summary(bytes: &[u8]) -> Value {
    let Some(forms) = sexpr::forms(bytes) else {
        return json!({ "ok": false, "error": "Unbalanced or incomplete .kicad_pcb S-expression" });
    };
    let facts = drawings::facts(bytes);
    let mut nets: Vec<String> = Vec::new();
    let mut footprints: Vec<Value> = Vec::new();
    let mut bom_groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut segments = 0usize;
    let mut vias = 0usize;
    let mut zones = 0usize;

    for f in forms {
        let sx = sexpr::parse(f);
        match sx.name() {
            "net" => {
                let name = sx.arg(1);
                if !name.is_empty() {
                    nets.push(name.to_string());
                }
            }
            "segment" | "arc" => segments += 1,
            "via" => vias += 1,
            "zone" => zones += 1,
            "footprint" | "module" => {
                let lib = sx.arg(0).to_string();
                let layer = sx.attr("layer").to_string();
                let at = sx.get("at");
                let x = at.f(0);
                let y = at.f(1);
                let rot = at.f(2);
                let mut refdes = String::new();
                let mut value = String::new();
                for ch in sx.args() {
                    match ch.name() {
                        "property" => {
                            let k = ch.arg(0);
                            let v = ch.arg(1);
                            if k == "Reference" {
                                refdes = v.to_string();
                            } else if k == "Value" {
                                value = v.to_string();
                            }
                        }
                        "fp_text" => {
                            let k = ch.arg(0);
                            let v = ch.arg(1);
                            if k == "reference" && refdes.is_empty() {
                                refdes = v.to_string();
                            } else if k == "value" && value.is_empty() {
                                value = v.to_string();
                            }
                        }
                        _ => {}
                    }
                }
                if !refdes.is_empty() {
                    bom_groups
                        .entry((value.clone(), lib.clone()))
                        .or_default()
                        .push(refdes.clone());
                }
                footprints.push(json!({
                    "ref": refdes,
                    "value": value,
                    "footprint": lib,
                    "layer": layer,
                    "x": (x * 100.0).round() / 100.0,
                    "y": (y * 100.0).round() / 100.0,
                    "rot": rot,
                }));
            }
            _ => {}
        }
    }

    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for poly in &facts.edges {
        for p in poly {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
    }
    let width_mm = if min_x.is_finite() { ((max_x - min_x) * 100.0).round() / 100.0 } else { 0.0 };
    let height_mm = if min_y.is_finite() { ((max_y - min_y) * 100.0).round() / 100.0 } else { 0.0 };

    let bom: Vec<Value> = bom_groups
        .into_iter()
        .map(|((val, fp), mut refs)| {
            refs.sort();
            json!({
                "value": val,
                "footprint": fp,
                "qty": refs.len(),
                "refs": refs,
            })
        })
        .collect();

    let stackup: Vec<Value> = facts
        .stack
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "kind": p.kind,
                "thicknessMm": p.thickness,
                "material": p.material,
                "color": p.color,
            })
        })
        .collect();

    json!({
        "ok": true,
        "widthMm": width_mm,
        "heightMm": height_mm,
        "thicknessMm": facts.thickness,
        "copperLayers": facts.copper,
        "finish": facts.finish,
        "footprintCount": footprints.len(),
        "netCount": nets.len(),
        "segmentCount": segments,
        "viaCount": vias,
        "zoneCount": zones,
        "holeCount": facts.holes.len(),
        "nets": nets,
        "bom": bom,
        "footprints": footprints,
        "stackup": stackup,
    })
}
