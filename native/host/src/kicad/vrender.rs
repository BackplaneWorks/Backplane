//! Hub-side MCP tool `viewer_render`: render KiCad schematics, 2D PCBs, 3D PCBs, and STEP/GLB/STL
//! mechanical models to cached PNGs with optional hierarchical sheet selection and refdes/bbox zoom crops.
use super::{board, render, schematic, sexpr, svgpic};
use crate::agents::proc::file_work;
use crate::hub::Hub;
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_PCB_LAYERS: &[&str] = &["F.Cu", "B.Cu", "F.Mask", "F.SilkS", "Edge.Cuts"];
const DEFAULT_PCB3D_VIEWS: &[&str] = &["top", "bottom", "iso"];
const DEFAULT_MECH_VIEWS: &[&str] = &["iso", "front", "top", "right"];
const DEFAULT_2D_WIDTH: u32 = 1600;
const DEFAULT_3D_WIDTH: u32 = 1200;
const DEFAULT_PCB_MARGIN_MM: f64 = 6.0;
const DEFAULT_SCH_MARGIN_MM: f64 = 10.0;
const MAX_INLINE_IMAGES: usize = 4;
const MAX_SINGLE_INLINE_BYTES: usize = 3_500_000;
const MAX_INLINE_BYTES: usize = 6 << 20;
const MAX_SHEETS_ALL: usize = 8;
const CLI_TIMEOUT: Duration = Duration::from_secs(120);

fn unique_part_path(target: &Path, suffix: &str) -> PathBuf {
    static PART_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("part");
    let name = format!("{stem}.{pid}.{seq}.{suffix}");
    match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(name),
        _ => PathBuf::from(name),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Schematic,
    Pcb,
    Pcb3d,
    Mech,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Schematic => "schematic",
            Kind::Pcb => "pcb",
            Kind::Pcb3d => "3d",
            Kind::Mech => "mech",
        }
    }

    pub fn from_ext(path: &str) -> Result<Self, String> {
        let low = path.to_ascii_lowercase();
        if low.ends_with(".kicad_sch") {
            Ok(Kind::Schematic)
        } else if low.ends_with(".kicad_pcb") {
            Ok(Kind::Pcb)
        } else if mech_ext(&low) {
            Ok(Kind::Mech)
        } else {
            Err(format!(
                "unsupported file extension for viewer_render: {path} (expected .kicad_sch, .kicad_pcb, plain, packed or XML STEP, .osd, .glb, .stl, .sc, or .solidcraft)"
            ))
        }
    }

    pub fn parse(raw: &str, path: &str) -> Result<Self, String> {
        let trimmed = raw.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            return Self::from_ext(path);
        }
        let k = match trimmed.as_str() {
            "schematic" | "sch" => Kind::Schematic,
            "pcb" | "board" => Kind::Pcb,
            "3d" | "pcb3d" => Kind::Pcb3d,
            "mech" | "model" => Kind::Mech,
            _ => {
                return Err(format!(
                    "unknown kind {raw:?} (expected schematic, pcb, 3d, or mech)"
                ))
            }
        };
        let low = path.to_ascii_lowercase();
        let compatible = match k {
            Kind::Schematic => low.ends_with(".kicad_sch"),
            Kind::Pcb | Kind::Pcb3d => low.ends_with(".kicad_pcb"),
            Kind::Mech => mech_ext(&low),
        };
        if !compatible {
            return Err(format!(
                "kind {:?} does not match file extension of {path}",
                k.as_str()
            ));
        }
        Ok(k)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bbox {
    pub x_mm: f64,
    pub y_mm: f64,
    pub w_mm: f64,
    pub h_mm: f64,
}

impl Bbox {
    pub fn expand(self, margin_mm: f64) -> Self {
        let m = margin_mm.max(0.0);
        Bbox {
            x_mm: self.x_mm - m,
            y_mm: self.y_mm - m,
            w_mm: (self.w_mm + 2.0 * m).max(0.5),
            h_mm: (self.h_mm + 2.0 * m).max(0.5),
        }
    }

    pub fn to_json(self) -> Value {
        json!({
            "x_mm": round4(self.x_mm),
            "y_mm": round4(self.y_mm),
            "w_mm": round4(self.w_mm),
            "h_mm": round4(self.h_mm),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Focus {
    Refdes(String),
    Box(Bbox),
}

/// First-class intermediate review view specification (`review-view`).
/// Supports highlighting nets, footprints, ratsnest, pad nets, courtyards, DRC markers,
/// callout pins (`{x, y, label}` / `{ref, label}` / `{net, label}`), and a color legend.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ReviewViewSpec {
    pub nets: Vec<String>,
    pub footprints: Vec<String>,
    pub layers: Vec<String>,
    pub dim_others: bool,
    pub show_ratsnest: bool,
    pub show_pad_nets: bool,
    pub show_courtyards: bool,
    pub show_drc: bool,
    pub focus_mode: Option<String>,
    pub callouts: Vec<Value>,
    pub show_legend: bool,
    pub sync_editor: bool,
    pub title: Option<String>,
}

impl ReviewViewSpec {
    fn parse(a: &Value, default_layers: &[String]) -> Result<Option<Self>, String> {
        let src = a
            .get("review_view")
            .or_else(|| a.get("review"))
            .filter(|v| v.is_object())
            .unwrap_or(a);

        let has_review_fields = a.get("review_view").and_then(Value::as_object).is_some()
            || a.get("review").and_then(Value::as_object).is_some()
            || src.get("nets").is_some()
            || src.get("footprints").is_some()
            || src.get("callouts").is_some()
            || src.get("dim_others").is_some()
            || src.get("show_ratsnest").is_some()
            || src.get("show_pad_nets").is_some()
            || src.get("show_courtyards").is_some()
            || src.get("show_drc").is_some()
            || src.get("show_legend").is_some()
            || src.get("sync_editor").is_some();
        if !has_review_fields {
            return Ok(None);
        }

        let nets = parse_str_list(src.get("nets"), "nets")?.unwrap_or_default();
        let footprints = parse_str_list(src.get("footprints"), "footprints")?.unwrap_or_default();
        let layers = parse_str_list(src.get("layers"), "layers")?
            .unwrap_or_else(|| default_layers.to_vec());
        let bool_opt = |k: &str, d: bool| src.get(k).and_then(Value::as_bool).unwrap_or(d);
        let focus_mode = src
            .get("focus")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| matches!(s.as_str(), "auto" | "board"));
        let callouts = match src.get("callouts") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(arr)) => arr.clone(),
            Some(_) => return Err("callouts must be an array of {x,y,label} / {ref,label} / {net,label} objects".into()),
        };
        for c in &callouts {
            if c["label"].as_str().is_none_or(|s| s.trim().is_empty())
                || !(c["ref"].is_string() || c["net"].is_string() || (c["x"].is_number() && c["y"].is_number())) {
                return Err("A review callout needs a label and either ref, net or x and y in mm".into());
            }
        }
        let title = src
            .get("title")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Ok(Some(ReviewViewSpec {
            nets,
            footprints,
            layers,
            dim_others: bool_opt("dim_others", true),
            show_ratsnest: bool_opt("show_ratsnest", false),
            show_pad_nets: bool_opt("show_pad_nets", false),
            show_courtyards: bool_opt("show_courtyards", false),
            show_drc: bool_opt("show_drc", false),
            focus_mode,
            callouts,
            show_legend: bool_opt("show_legend", true),
            sync_editor: bool_opt("sync_editor", false),
            title,
        }))
    }

    fn cache_json(&self) -> String {
        json!({
            "nets": self.nets,
            "footprints": self.footprints,
            "layers": self.layers,
            "dim_others": self.dim_others,
            "show_ratsnest": self.show_ratsnest,
            "show_pad_nets": self.show_pad_nets,
            "show_courtyards": self.show_courtyards,
            "show_drc": self.show_drc,
            "focus_mode": self.focus_mode,
            "callouts": self.callouts,
            "show_legend": self.show_legend,
            "title": self.title,
        })
        .to_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub kind: Kind,
    pub sheet: Option<String>,
    pub layers: Vec<String>,
    pub views: Vec<String>,
    pub focus: Option<Focus>,
    pub margin_mm: Option<f64>,
    pub width: Option<u32>,
    pub dpi: Option<f64>,
    pub inline: bool,
    pub review_view: Option<ReviewViewSpec>,
}

fn round4(v: f64) -> f64 {
    (v * 10000.0).round() / 10000.0
}

fn num_f64(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
}

fn parse_u32(v: Option<&Value>, name: &str) -> Result<Option<u32>, String> {
    let Some(v) = v else { return Ok(None) };
    if v.is_null() {
        return Ok(None);
    }
    if let Some(n) = v.as_u64() {
        return Ok(Some(n.min(u32::MAX as u64) as u32));
    }
    if let Some(f) = v.as_f64() {
        if f.is_finite() && f >= 1.0 {
            return Ok(Some(f.round().min(u32::MAX as f64) as u32));
        }
    }
    Err(format!("{name} must be a positive number"))
}

fn parse_focus(v: Option<&Value>) -> Result<Option<Focus>, String> {
    let Some(v) = v else { return Ok(None) };
    if v.is_null() {
        return Ok(None);
    }
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Focus::Refdes(t.to_string())))
            }
        }
        Value::Object(o) => {
            let x = num_f64(o.get("x_mm"))
                .filter(|x| x.is_finite())
                .ok_or_else(|| "focus.x_mm must be a finite number".to_string())?;
            let y = num_f64(o.get("y_mm"))
                .filter(|y| y.is_finite())
                .ok_or_else(|| "focus.y_mm must be a finite number".to_string())?;
            let w = num_f64(o.get("w_mm"))
                .filter(|w| w.is_finite() && *w > 0.0)
                .ok_or_else(|| "focus.w_mm must be a positive number".to_string())?;
            let h = num_f64(o.get("h_mm"))
                .filter(|h| h.is_finite() && *h > 0.0)
                .ok_or_else(|| "focus.h_mm must be a positive number".to_string())?;
            Ok(Some(Focus::Box(Bbox {
                x_mm: x,
                y_mm: y,
                w_mm: w,
                h_mm: h,
            })))
        }
        _ => Err("focus must be a reference designator string (e.g. \"U2\") or {x_mm, y_mm, w_mm, h_mm}".into()),
    }
}

fn parse_str_list(v: Option<&Value>, name: &str) -> Result<Option<Vec<String>>, String> {
    let Some(v) = v else { return Ok(None) };
    if v.is_null() {
        return Ok(None);
    }
    let Some(arr) = v.as_array() else {
        return Err(format!("{name} must be an array of strings"));
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(s) = item.as_str() else {
            return Err(format!("{name} entries must be strings"));
        };
        let t = s.trim();
        if !t.is_empty() {
            out.push(t.to_string());
        }
    }
    if out.is_empty() {
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

fn normalize_pcb3d_view(v: &str) -> Result<String, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "top" => Ok("top".into()),
        "bottom" => Ok("bottom".into()),
        "iso" => Ok("iso".into()),
        "iso_bottom" | "iso-bottom" => Ok("iso_bottom".into()),
        "front" => Ok("front".into()),
        "back" => Ok("back".into()),
        "left" => Ok("left".into()),
        "right" => Ok("right".into()),
        _ => Err(format!(
            "unsupported 3D PCB view {v:?} (expected top, bottom, iso, iso_bottom, front, back, left, or right)"
        )),
    }
}

fn normalize_mech_view(v: &str) -> Result<String, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "iso" => Ok("iso".into()),
        "front" => Ok("front".into()),
        "back" => Ok("back".into()),
        "top" => Ok("top".into()),
        "bottom" => Ok("bottom".into()),
        "right" => Ok("right".into()),
        "left" => Ok("left".into()),
        _ => Err(format!(
            "unsupported mech view {v:?} (expected iso, front, back, top, bottom, right, or left)"
        )),
    }
}

impl Params {
    pub fn parse(path: &str, a: &Value) -> Result<Self, String> {
        let raw_kind = a.get("kind").and_then(Value::as_str).unwrap_or("");
        let kind = Kind::parse(raw_kind, path)?;

        let sheet = match a.get("sheet") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            }
            Some(Value::Number(n)) => match n.as_u64() {
                Some(p) if p >= 1 => Some(p.to_string()),
                _ => return Err("numeric sheet must be a positive integer page number".into()),
            },
            Some(_) => return Err("sheet must be a string or positive integer page number".into()),
        };

        let layers = match parse_str_list(a.get("layers"), "layers")? {
            Some(ls) => ls,
            None => DEFAULT_PCB_LAYERS.iter().map(|s| (*s).to_string()).collect(),
        };

        let raw_views = parse_str_list(a.get("views"), "views")?;
        let views = match kind {
            Kind::Pcb3d => {
                let vs = raw_views
                    .unwrap_or_else(|| DEFAULT_PCB3D_VIEWS.iter().map(|s| (*s).to_string()).collect());
                vs.iter()
                    .map(|v| normalize_pcb3d_view(v))
                    .collect::<Result<Vec<_>, _>>()?
            }
            Kind::Mech => {
                let vs = raw_views
                    .unwrap_or_else(|| DEFAULT_MECH_VIEWS.iter().map(|s| (*s).to_string()).collect());
                vs.iter()
                    .map(|v| normalize_mech_view(v))
                    .collect::<Result<Vec<_>, _>>()?
            }
            Kind::Schematic | Kind::Pcb => raw_views.unwrap_or_default(),
        };

        // Let Blood choose all copper touched by the review when no layers were requested.
        let review_view = ReviewViewSpec::parse(a, if a.get("layers").is_some() { &layers } else { &[] })?;
        let raw_focus = a
            .get("focus")
            .or_else(|| a.get("review_view").and_then(|v| v.get("focus")))
            .or_else(|| a.get("review").and_then(|v| v.get("focus")));
        let focus = match raw_focus.and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("auto") | Some("board") => None,
            _ => parse_focus(raw_focus)?,
        };
        if focus.is_some() && !matches!(kind, Kind::Schematic | Kind::Pcb) {
            return Err(format!(
                "focus is only supported for schematic and 2D pcb renders (got kind {:?})",
                kind.as_str()
            ));
        }

        let margin_mm = match a.get("margin_mm") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let m = num_f64(Some(v))
                    .filter(|m| m.is_finite() && *m >= 0.0)
                    .ok_or_else(|| "margin_mm must be a non-negative finite number".to_string())?;
                Some(m.clamp(0.0, 200.0))
            }
        };

        let width = parse_u32(a.get("width"), "width")?.map(|w| match kind {
            Kind::Schematic | Kind::Pcb => w.clamp(200, 3200),
            Kind::Pcb3d | Kind::Mech => w.clamp(200, 2400),
        });

        let dpi = match a.get("dpi") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let d = num_f64(Some(v))
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .ok_or_else(|| "dpi must be a positive finite number".to_string())?;
                Some(d.clamp(36.0, 1200.0))
            }
        };

        let inline = match a.get("inline") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("inline must be a boolean".into()),
        };

        Ok(Params {
            kind,
            sheet,
            layers,
            views,
            focus,
            margin_mm,
            width,
            dpi,
            inline,
            review_view,
        })
    }

    fn effective_margin_for_refdes(&self) -> f64 {
        self.margin_mm.unwrap_or(match self.kind {
            Kind::Pcb => DEFAULT_PCB_MARGIN_MM,
            Kind::Schematic => DEFAULT_SCH_MARGIN_MM,
            Kind::Pcb3d | Kind::Mech => 0.0,
        })
    }
}

/// Read `(width, height)` from a PNG's IHDR header.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 {
        return None;
    }
    if &bytes[0..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (w > 0 && h > 0).then_some((w, h))
}

/// Deterministic cache key for `(content_hash, cli_version, params)`.
pub fn cache_key(content_hash: &str, cli_version: &str, params: &Params) -> String {
    let mut h = Sha256::new();
    let mut feed = |k: &str, v: &str| {
        h.update(k.as_bytes());
        h.update(b"=");
        h.update((v.len() as u64).to_le_bytes());
        h.update(v.as_bytes());
        h.update(b"\n");
    };
    feed("v", "vrender-v1");
    feed("cli", cli_version);
    feed("hash", content_hash);
    feed("kind", params.kind.as_str());
    feed("sheet", params.sheet.as_deref().unwrap_or(""));
    if matches!(params.kind, Kind::Pcb) {
        feed("layers", &params.layers.join(","));
    }
    if matches!(params.kind, Kind::Pcb3d | Kind::Mech) {
        feed("views", &params.views.join(","));
    }
    match &params.focus {
        None => feed("focus", ""),
        Some(Focus::Refdes(r)) => feed("focus", &format!("ref:{r}")),
        Some(Focus::Box(b)) => feed(
            "focus",
            &format!(
                "box:{:.4},{:.4},{:.4},{:.4}",
                b.x_mm, b.y_mm, b.w_mm, b.h_mm
            ),
        ),
    }
    feed(
        "margin",
        &params
            .margin_mm
            .map(|m| format!("{m:.4}"))
            .unwrap_or_default(),
    );
    feed(
        "width",
        &params.width.map(|w| w.to_string()).unwrap_or_default(),
    );
    feed(
        "dpi",
        &params.dpi.map(|d| format!("{d:.4}")).unwrap_or_default(),
    );
    if let Some(rv) = &params.review_view {
        feed("review_view_flags_v1", &rv.cache_json());
    }
    hex::encode(h.finalize())[..24].to_string()
}

fn sha256_file_into(h: &mut Sha256, path: &Path) -> Result<(), String> {
    use std::io::Read;
    let mut f = crate::plat::open_file(path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut buf = [0u8; 65536];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("could not read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(())
}

/// Extract `(Sheetname, Sheetfile)` entries from a `.kicad_sch`.
pub fn sch_subsheets(sch_bytes: &[u8]) -> Vec<(String, String)> {
    let Some(forms) = sexpr::forms(sch_bytes) else {
        return vec![];
    };
    let mut out = vec![];
    for f in forms {
        if schematic::head(f) != b"sheet" {
            continue;
        }
        let x = sexpr::parse(f);
        let name = schematic::sheet_prop(&x, "Sheetname", "Sheet name").to_string();
        let file = schematic::sheet_prop(&x, "Sheetfile", "Sheet file").to_string();
        if !file.is_empty() {
            out.push((name, file));
        }
    }
    out
}

fn collect_sch_files(root: &Path, depth: u32, seen: &mut BTreeSet<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(canon) = crate::plat::fs::canonicalize(root).or_else(|_| Ok::<_, std::io::Error>(root.to_path_buf())) else {
        return;
    };
    if !seen.insert(canon) {
        return;
    }
    let Ok(bytes) = crate::plat::read_file(root) else {
        return;
    };
    let Some(dir) = root.parent() else {
        return;
    };
    for (_name, rel) in sch_subsheets(&bytes) {
        let child = dir.join(&rel);
        if child.is_file() {
            collect_sch_files(&child, depth + 1, seen);
        }
    }
}

fn sibling_pro(path: &Path) -> Option<PathBuf> {
    if path.extension().is_some_and(|e| e == "kicad_sch") {
        return super::plotread::schematic_project(path, None);
    }
    let pro = super::ipc::pro_of(&path.to_string_lossy());
    if pro.is_empty() {
        None
    } else {
        let p = PathBuf::from(pro);
        p.is_file().then_some(p)
    }
}

/// If `path` is a hierarchical subsheet, resolve to `(root_schematic, Some(auto_sheet_name))`.
/// Otherwise returns `(path, None)`.
pub fn resolve_root_schematic(path: &Path) -> (PathBuf, Option<String>) {
    let Some(dir) = path.parent() else {
        return (path.to_path_buf(), None);
    };
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return (path.to_path_buf(), None);
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name)
        .to_string();

    if let Some(pro) = sibling_pro(path) {
        if let Some(pro_stem) = pro.file_stem().and_then(|s| s.to_str()) {
            let root_cand = pro.with_file_name(format!("{pro_stem}.kicad_sch"));
            if root_cand.is_file() && root_cand != path {
                let mut tree = BTreeSet::new();
                collect_sch_files(&root_cand, 0, &mut tree);
                let canon_self = crate::plat::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
                if tree.contains(&canon_self) {
                    if let Ok(bytes) = crate::plat::read_file(&root_cand) {
                        let subs = sch_subsheets(&bytes);
                        if let Some((sname, _)) = subs.iter().find(|(_, f)| {
                            Path::new(f).file_name().and_then(|n| n.to_str()) == Some(file_name)
                        }) {
                            return (
                                root_cand,
                                Some(if sname.is_empty() { stem } else { sname.clone() }),
                            );
                        }
                    }
                    return (root_cand, Some(stem));
                }
            }
        }
    }

    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut cands: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p != path
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("kicad_sch"))
            })
            .collect();
        cands.sort();
        for cand in cands {
            if let Ok(bytes) = std::fs::read(&cand) {
                if let Some((sname, _)) = sch_subsheets(&bytes).into_iter().find(|(_, f)| {
                    Path::new(f).file_name().and_then(|n| n.to_str()) == Some(file_name)
                }) {
                    return (
                        cand,
                        Some(if sname.is_empty() { stem } else { sname }),
                    );
                }
            }
        }
    }

    (path.to_path_buf(), None)
}

fn content_hash_for(path: &Path, kind: Kind) -> Result<String, String> {
    let mut h = Sha256::new();
    match kind {
        Kind::Schematic => {
            h.update(b"schematic-hops-v1\0");
            let mut files = BTreeSet::new();
            collect_sch_files(path, 0, &mut files);
            if files.is_empty() {
                files.insert(path.to_path_buf());
            }
            for f in &files {
                h.update(f.to_string_lossy().as_bytes());
                h.update(b"\0");
                sha256_file_into(&mut h, f)?;
            }
            if let Some(pro) = sibling_pro(path) {
                h.update(b"pro\0");
                let _ = sha256_file_into(&mut h, &pro);
            }
        }
        Kind::Pcb | Kind::Pcb3d => {
            sha256_file_into(&mut h, path)?;
            if let Some(pro) = sibling_pro(path) {
                h.update(b"pro\0");
                let _ = sha256_file_into(&mut h, &pro);
            }
        }
        Kind::Mech => {
            sha256_file_into(&mut h, path)?;
        }
    }
    Ok(hex::encode(h.finalize()))
}

struct AccBox {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    any: bool,
}

impl AccBox {
    fn new() -> Self {
        AccBox {
            x0: f64::INFINITY,
            y0: f64::INFINITY,
            x1: f64::NEG_INFINITY,
            y1: f64::NEG_INFINITY,
            any: false,
        }
    }

    fn add_pt(&mut self, x: f64, y: f64, r: f64) {
        if x.is_finite() && y.is_finite() && r.is_finite() {
            self.x0 = self.x0.min(x - r);
            self.y0 = self.y0.min(y - r);
            self.x1 = self.x1.max(x + r);
            self.y1 = self.y1.max(y + r);
            self.any = true;
        }
    }

    fn add_prim(&mut self, prim: &board::Prim) {
        match prim {
            board::Prim::Seg { a, b, w } => {
                let r = (*w as f64) * 0.5;
                self.add_pt(a.x as f64, a.y as f64, r);
                self.add_pt(b.x as f64, b.y as f64, r);
            }
            board::Prim::Line { ps, w } | board::Prim::Poly { ps, w, .. } => {
                let r = (*w as f64) * 0.5;
                for p in ps {
                    self.add_pt(p.x as f64, p.y as f64, r);
                }
            }
            board::Prim::Circ { c, r, w, .. } => {
                self.add_pt(c.x as f64, c.y as f64, (*r as f64) + (*w as f64) * 0.5);
            }
            board::Prim::Tint { ps, .. } => {
                for p in ps {
                    self.add_pt(p.x as f64, p.y as f64, 0.0);
                }
            }
        }
    }

    fn finish(self) -> Option<Bbox> {
        self.any.then(|| Bbox {
            x_mm: self.x0,
            y_mm: self.y0,
            w_mm: (self.x1 - self.x0).max(0.5),
            h_mm: (self.y1 - self.y0).max(0.5),
        })
    }
}

/// Extract a footprint's bounding box in board millimetres by reference designator.
pub fn pcb_refdes_bbox(pcb_bytes: &[u8], refdes: &str) -> Option<Bbox> {
    let want = refdes.trim();
    if want.is_empty() {
        return None;
    }
    let forms = sexpr::forms(pcb_bytes)?;
    let mut found_ci = None;
    let mut matched = None;
    for form in forms {
        if !matches!(schematic::head(form), b"footprint" | b"module") {
            continue;
        }
        let x = sexpr::parse(form);
        let r = crate::plan::geom::footprint_ref(&x);
        if r == want {
            matched = Some(x);
            break;
        } else if found_ci.is_none() && r.eq_ignore_ascii_case(want) {
            found_ci = Some(x);
        }
    }
    let x = matched.or(found_ci)?;
    let mut items = Vec::new();
    board::form(&mut items, &x, 0, 0);

    let mut geom = AccBox::new();
    let mut all = AccBox::new();
    for it in &items {
        all.add_prim(&it.prim);
        if !it.info.starts_with("text") {
            geom.add_prim(&it.prim);
        }
    }
    if let Some(b) = geom.finish().or_else(|| all.finish()) {
        return Some(b);
    }
    let pl = board::fp_place(&x);
    Some(Bbox {
        x_mm: pl.x as f64 - 0.5,
        y_mm: pl.y as f64 - 0.5,
        w_mm: 1.0,
        h_mm: 1.0,
    })
}

fn info_ref_value(info: &str) -> Option<&str> {
    for part in info.split(';') {
        if let Some(r) = part.strip_prefix("ref=") {
            return Some(r);
        }
        if let Some(r) = part.strip_prefix("symbol=") {
            return Some(r);
        }
    }
    None
}

fn ref_matches(candidate: &str, want: &str, allow_unit_suffix: bool) -> bool {
    if candidate.eq_ignore_ascii_case(want) {
        return true;
    }
    if allow_unit_suffix
        && candidate.len() > want.len()
        && candidate[..want.len()].eq_ignore_ascii_case(want)
    {
        let suf = &candidate[want.len()..];
        return suf.len() <= 2 && suf.chars().all(|c| c.is_ascii_uppercase());
    }
    false
}

/// Extract a schematic symbol's bounding box in sheet millimetres by reference designator.
pub fn sch_refdes_bbox(sch_bytes: &[u8], refdes: &str) -> Option<Bbox> {
    let want = refdes.trim();
    if want.is_empty() {
        return None;
    }
    let forms = sexpr::forms(sch_bytes)?;
    let order: Vec<u32> = (0..forms.len() as u32).collect();
    let items = schematic::items(&forms, &|n, f| (0..n).map(f).collect(), &order);

    for allow_unit in [false, true] {
        let mut acc = AccBox::new();
        for it in &items {
            if let Some(r) = info_ref_value(&it.info) {
                if ref_matches(r, want, allow_unit) {
                    acc.add_prim(&it.prim);
                }
            }
        }
        if let Some(b) = acc.finish() {
            return Some(b);
        }
    }

    // Fallback: symbol form exists even without drawable library primitives.
    for form in &forms {
        if schematic::head(form) != b"symbol" {
            continue;
        }
        let x = sexpr::parse(form);
        let r = board::prop(&x, "Reference");
        if ref_matches(r, want, true) {
            let p = board::at(&x, "at");
            return Some(Bbox {
                x_mm: p.x as f64 - 2.5,
                y_mm: p.y as f64 - 2.5,
                w_mm: 5.0,
                h_mm: 5.0,
            });
        }
    }
    None
}

fn parse_viewbox(raw: &str) -> Result<Bbox, String> {
    let nums: Vec<f64> = raw
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| format!("invalid SVG viewBox: {raw:?}"))?;
    if nums.len() != 4 || nums.iter().any(|v| !v.is_finite()) || nums[2] <= 0.0 || nums[3] <= 0.0 {
        return Err(format!("invalid SVG viewBox: {raw:?}"));
    }
    Ok(Bbox {
        x_mm: nums[0],
        y_mm: nums[1],
        w_mm: nums[2],
        h_mm: nums[3],
    })
}

fn find_svg_tag_bounds(svg: &str) -> Result<(usize, usize), String> {
    let mut idx = 0;
    while let Some(rel) = svg[idx..].find("<svg") {
        let start = idx + rel;
        let after = svg.as_bytes().get(start + 4).copied();
        if matches!(after, Some(b' ' | b'\t' | b'\r' | b'\n' | b'>')) {
            let bytes = svg.as_bytes();
            let mut i = start + 4;
            let mut quote: Option<u8> = None;
            while i < bytes.len() {
                let b = bytes[i];
                match quote {
                    Some(q) => {
                        if b == q {
                            quote = None;
                        }
                    }
                    None => {
                        if b == b'"' || b == b'\'' {
                            quote = Some(b);
                        } else if b == b'>' {
                            return Ok((start, i));
                        }
                    }
                }
                i += 1;
            }
            return Err("unterminated <svg> tag".into());
        }
        idx = start + 4;
    }
    Err("exported SVG contains no <svg> tag".into())
}

fn parse_svg_attrs(inner: &str) -> Vec<(String, String)> {
    let bytes = inner.as_bytes();
    let mut i = 0;
    let mut attrs = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = inner[name_start..i].to_string();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let val = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let vs = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let s = inner[vs..i].to_string();
                if i < bytes.len() {
                    i += 1;
                }
                s
            } else {
                let vs = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                inner[vs..i].to_string()
            };
            attrs.push((name, val));
        } else if !name.is_empty() {
            attrs.push((name, String::new()));
        }
    }
    attrs
}

/// Rewrite an exported KiCad SVG's `viewBox`, `width`, `height` (in mm) and optionally inject a dark background `<rect>`.
pub fn rewrite_svg_viewport(svg: &str, focus: Option<Bbox>, dark_bg: bool) -> Result<(String, Bbox), String> {
    let (start, gt) = find_svg_tag_bounds(svg)?;
    let self_closing = gt > start && svg.as_bytes()[gt - 1] == b'/';
    let attr_end = if self_closing { gt - 1 } else { gt };
    let attrs = parse_svg_attrs(&svg[start + 4..attr_end]);

    let orig_vb = attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("viewBox"))
        .map(|(_, v)| parse_viewbox(v))
        .transpose()?
        .unwrap_or(Bbox {
            x_mm: 0.0,
            y_mm: 0.0,
            w_mm: 297.0,
            h_mm: 210.0,
        });

    let target = match focus {
        Some(f) => Bbox {
            x_mm: f.x_mm,
            y_mm: f.y_mm,
            w_mm: f.w_mm.max(0.5),
            h_mm: f.h_mm.max(0.5),
        },
        None => orig_vb,
    };

    let mut out = String::with_capacity(svg.len() + 256);
    out.push_str(&svg[..start]);
    out.push_str("<svg");
    for (k, v) in &attrs {
        if k.eq_ignore_ascii_case("width")
            || k.eq_ignore_ascii_case("height")
            || k.eq_ignore_ascii_case("viewBox")
        {
            continue;
        }
        out.push(' ');
        out.push_str(k);
        if !v.is_empty() {
            out.push_str("=\"");
            out.push_str(v);
            out.push('"');
        }
    }
    out.push_str(&format!(
        " width=\"{:.4}mm\" height=\"{:.4}mm\" viewBox=\"{:.4} {:.4} {:.4} {:.4}\"",
        target.w_mm, target.h_mm, target.x_mm, target.y_mm, target.w_mm, target.h_mm
    ));
    if self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
        if dark_bg {
            out.push_str(&format!(
                "\n<rect x=\"{:.4}\" y=\"{:.4}\" width=\"{:.4}\" height=\"{:.4}\" fill=\"#14161a\"/>",
                target.x_mm, target.y_mm, target.w_mm, target.h_mm
            ));
        }
    }
    out.push_str(&svg[gt + 1..]);
    Ok((out, target))
}

/// Compute target `(width, height)` in pixels from `viewBox` dimensions and optional `width` or `dpi`.
pub fn target_pixel_size(vb: Bbox, width: Option<u32>, dpi: Option<f64>) -> (u32, u32) {
    let mut w = if let Some(w) = width {
        w.clamp(200, 3200)
    } else if let Some(d) = dpi {
        ((vb.w_mm / 25.4) * d.clamp(36.0, 1200.0))
            .round()
            .clamp(200.0, 3200.0) as u32
    } else {
        DEFAULT_2D_WIDTH
    };
    let aspect = vb.h_mm / vb.w_mm.max(0.01);
    let mut h = ((w as f64) * aspect).round().max(1.0) as u32;
    if h > 2400 {
        w = ((w as f64) * (2400.0 / h as f64)).round().max(200.0) as u32;
        h = 2400;
    }
    (w, h)
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let runnable = |p: &Path| {
        #[cfg(unix)]
        {
            use crate::plat::fs::PermissionsExt;
            std::fs::metadata(p)
                .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        }
        #[cfg(not(unix))]
        {
            p.is_file()
        }
    };
    let names = if std::env::consts::EXE_SUFFIX.is_empty() {
        vec![name.to_string()]
    } else {
        vec![
            format!("{name}{}", std::env::consts::EXE_SUFFIX),
            name.to_string(),
        ]
    };
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for cand_name in &names {
            let p = dir.join(cand_name);
            if runnable(&p) {
                return Some(p);
            }
        }
    }
    None
}

async fn run_local_with_dirs(
    program: &Path,
    args: &[String],
    headless_display: bool,
    dll_dir: Option<&Path>,
    kicad_config: Option<&Path>,
) -> Result<std::process::Output, String> {
    let mut cmd = crate::proc::tokio_cmd(crate::proc::Kind::Local, program);
    cmd.args(args);
    cmd.kill_on_drop(true);
    if headless_display {
        cmd.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    }
    cmd.envs(super::blood::model_env(&program.to_string_lossy()));
    if let Some(dir) = kicad_config {
        cmd.env("KICAD_CONFIG_HOME", dir);
    }
    if let Some(dir) = dll_dir.filter(|d| d.is_dir()) {
        cmd.env("BACKPLANE_CAIRO_DLL_DIR", dir);
        let sep = if cfg!(windows) { ";" } else { ":" };
        let cur = std::env::var_os("PATH").unwrap_or_default();
        let mut combined = std::ffi::OsString::from(dir.as_os_str());
        if !cur.is_empty() {
            combined.push(sep);
            combined.push(cur);
        }
        cmd.env("PATH", combined);
    }
    let out = tokio::time::timeout(CLI_TIMEOUT, crate::proc::output(&mut cmd))
        .await
        .map_err(|_| format!("{} timed out after {}s", program.display(), CLI_TIMEOUT.as_secs()))?
        .map_err(|e| format!("failed to run {}: {e}", program.display()))?;
    Ok(out)
}

async fn run_local(program: &Path, args: &[String], headless_display: bool) -> Result<std::process::Output, String> {
    run_local_with_dirs(program, args, headless_display, None, None).await
}

/// Inline Python driver for `cairosvg`. On Windows (Python 3.8+), `ctypes.CDLL` ignores `PATH`
/// unless `os.add_dll_directory` is called, so we register bundled KiCad's `bin/` directory
/// (which ships `cairo-2.dll`, `pixman-1-0.dll`, `libpng16.dll`, etc.) before importing `cairosvg`.
fn cairosvg_python_code() -> &'static str {
    "import os, sys; d = os.environ.get('BACKPLANE_CAIRO_DLL_DIR'); (os.add_dll_directory(d) if d and hasattr(os, 'add_dll_directory') and os.path.isdir(d) else None); import cairosvg; cairosvg.svg2png(url=sys.argv[1], write_to=sys.argv[2], output_width=int(sys.argv[3]))"
}

/// SVGs drawn at once in this hub, whoever asks: two as ever, and up to `MAX_VIEWS_AT_ONCE` with a core left for the rest of the machine.
fn drawings_at_once(cores: usize) -> usize {
    cores.saturating_sub(1).clamp(2, MAX_VIEWS_AT_ONCE)
}

/// `svgpic::png` on a blocking thread, then written to `part_path` and renamed to `png_path` in one job there: a drawing given up on writes
/// nothing later, and a call given up on leaves no part file. A panic in the drawing is an error like any other. A few at a time in the whole hub (`drawings_at_once`): all the memory a drawing takes is given back after.
async fn draw_builtin(svg_path: &Path, part_path: &Path, png_path: &Path, px_w: u32) -> Result<(u32, u32), String> {
    static SEATS: std::sync::LazyLock<tokio::sync::Semaphore> = std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(drawings_at_once(views_room().0)));
    let svg = svg_path.to_path_buf();
    let drawing = async {
        let seat = SEATS.acquire().await.map_err(|e| e.to_string())?;
        tokio::task::spawn_blocking(move || {
            let _seat = seat;
            let drawn = std::fs::read_to_string(&svg).map_err(|e| e.to_string()).and_then(|text| svgpic::png(&text, px_w));
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            unsafe { libc::malloc_trim(0); }
            drawn
        })
        .await
        .map_err(|e| e.to_string())?
    };
    let (png, w, h) = tokio::time::timeout(CLI_TIMEOUT, drawing)
        .await
        .map_err(|_| format!("timed out after {}s", CLI_TIMEOUT.as_secs()))??;
    let (part, to) = (part_path.to_path_buf(), png_path.to_path_buf());
    file_work(move || {
        #[cfg(test)] crate::agents::proc::tests::note(&part, "write");
        let done = std::fs::write(&part, png).map_err(|e| e.to_string())
            .and_then(|()| crate::plat::fs::rename(&part, &to).map_err(|_| "the picture could not be put in place".to_string()));
        if done.is_err() { let _ = std::fs::remove_file(&part); }
        done
    })
    .await??;
    Ok((w, h))
}

async fn rasterize_svg_to_png(
    svg_path: &Path,
    png_path: &Path,
    px_w: u32,
    vb: Bbox,
    dll_dir: Option<&Path>,
) -> Result<(u32, u32), String> {
    let part_path = unique_part_path(png_path, "part.png");
    let svg_str = svg_path.to_string_lossy().into_owned();
    let part_str = part_path.to_string_lossy().into_owned();
    let w_str = px_w.to_string();

    let mut tried = Vec::new();
    let mut last_err = String::new();

    if svgpic::on() {
        match draw_builtin(svg_path, &part_path, png_path, px_w).await {
            Ok(dims) => return Ok(dims),
            Err(e) => last_err = clip_raster_output(&e, RASTER_ERR_MAX_CHARS, false).to_string(),
        }
        eprintln!("viewer_render: the built-in SVG drawing failed, asking the converters on the PATH: {last_err}");
        tried.push("built-in".into());
        last_err = format!("built-in: {last_err}");
    }

    let mut attempt = |label: &str, out: Result<std::process::Output, String>| -> Option<(u32, u32)> {
        tried.push(label.to_string());
        match out {
            Ok(o) if o.status.success() => {
                if let Ok(bytes) = std::fs::read(&part_path) {
                    if let Some((w, h)) = png_dimensions(&bytes) {
                        if crate::plat::fs::rename(&part_path, png_path).is_ok() {
                            return Some((w, h));
                        }
                    }
                }
                let _ = std::fs::remove_file(&part_path);
                last_err = format!("{label} produced no valid PNG");
                None
            }
            Ok(o) => {
                let _ = std::fs::remove_file(&part_path);
                last_err = format_raster_exit_error(label, o.status.code(), &o.stderr, &o.stdout);
                None
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part_path);
                last_err = format!("{label}: {e}");
                None
            }
        }
    };

    if let Some(bin) = find_on_path("rsvg-convert") {
        let args = vec!["-w".into(), w_str.clone(), "-o".into(), part_str.clone(), svg_str.clone()];
        if let Some(dims) = attempt("rsvg-convert", run_local(&bin, &args, false).await) {
            return Ok(dims);
        }
    }
    if let Some(bin) = find_on_path("resvg") {
        let args = vec!["--width".into(), w_str.clone(), svg_str.clone(), part_str.clone()];
        if let Some(dims) = attempt("resvg", run_local(&bin, &args, false).await) {
            return Ok(dims);
        }
    }
    for py_name in ["python3", "python"] {
        if let Some(bin) = find_on_path(py_name) {
            let code = cairosvg_python_code();
            let args = vec!["-c".into(), code.into(), svg_str.clone(), part_str.clone(), w_str.clone()];
            if let Some(dims) = attempt(&format!("{py_name}(cairosvg)"), run_local_with_dirs(&bin, &args, false, dll_dir, None).await) {
                return Ok(dims);
            }
        }
    }
    if let Some(bin) = find_on_path("inkscape") {
        let args = vec![
            "--export-type=png".into(),
            format!("--export-width={w_str}"),
            format!("--export-filename={part_str}"),
            svg_str.clone(),
        ];
        if let Some(dims) = attempt("inkscape", run_local(&bin, &args, true).await) {
            return Ok(dims);
        }
    }
    const IM_BINS: &[&str] = if cfg!(windows) { &["magick"] } else { &["magick", "convert"] };
    for &im_name in IM_BINS {
        if let Some(bin) = find_on_path(im_name) {
            // Allow high DPI for tiny deep-zoom focus crops (e.g. 2 mm box at 1600 px needs ~20,320 DPI) so ImageMagick never blurry-upscales.
            let density = ((px_w as f64) / (vb.w_mm.max(0.05) / 25.4)).clamp(36.0, 25400.0);
            let args = vec![
                "-background".into(),
                "none".into(),
                "-density".into(),
                format!("{density:.1}"),
                svg_str.clone(),
                "-resize".into(),
                format!("{w_str}x"),
                part_str.clone(),
            ];
            if let Some(dims) = attempt(im_name, run_local(&bin, &args, false).await) {
                return Ok(dims);
            }
        }
    }

    Err(raster_error(&tried, &last_err))
}

const RASTER_ERR_MAX_CHARS: usize = 300;

/// Keep at most `max_chars` Unicode scalar values from a converter's output:
/// from the end when `keep_tail` is true (e.g. a Python traceback, which puts
/// the exception line last), or from the start otherwise.
fn clip_raster_output(msg: &str, max_chars: usize, keep_tail: bool) -> &str {
    if !keep_tail {
        return match msg.char_indices().nth(max_chars) {
            Some((end, _)) => &msg[..end],
            None => msg,
        };
    }
    if max_chars == 0 {
        return "";
    }
    match msg.char_indices().rev().nth(max_chars - 1) {
        Some((start, _)) => &msg[start..],
        None => msg,
    }
}

fn format_raster_exit_error(label: &str, code: Option<i32>, stderr: &[u8], stdout: &[u8]) -> String {
    let raw = String::from_utf8_lossy(stderr);
    let trimmed = raw.trim();
    let fallback;
    let msg = if trimmed.is_empty() {
        fallback = String::from_utf8_lossy(stdout);
        fallback.trim()
    } else {
        trimmed
    };
    // Python tracebacks put the exception (e.g. `ModuleNotFoundError: No module named 'cairosvg'`)
    // at the end, so keep the tail rather than the leading stack frames.
    let keep_tail = label.ends_with("(cairosvg)");
    let snippet = clip_raster_output(msg, RASTER_ERR_MAX_CHARS, keep_tail);
    format!("{label} exited with {}: {snippet}", code.unwrap_or(-1))
}

/// Why no PNG came out, and what to install. Python is on most Linux systems without CairoSVG,
/// so a failed attempt can also mean that no converter is there. Said only after the built-in drawing failed, or when it is off.
fn raster_error(tried: &[String], last_err: &str) -> String {
    let what = if tried.is_empty() {
        "no SVG-to-PNG converter found".to_string()
    } else {
        format!(
            "SVG-to-PNG rasterization failed (tried {}): {last_err}",
            tried.join(", ")
        )
    };
    let need = if tried.iter().any(|t| t == "built-in") {
        "The hub draws schematics and 2D boards itself; what it cannot draw needs"
    } else {
        "Schematic and 2D board renders need"
    };
    format!(
        "{what}\n{need} one working converter on the hub's PATH: rsvg-convert (librsvg), resvg, CairoSVG for Python 3, Inkscape or ImageMagick."
    )
}

pub(super) struct StageDir(pub(super) PathBuf);
impl StageDir {
    pub(super) fn new(base: &Path) -> Result<Self, String> {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = base.join(format!(".tmp-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        #[cfg(test)] crate::agents::proc::tests::note(&dir, "write");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("could not create render staging dir {}: {e}", dir.display()))?;
        Ok(StageDir(dir))
    }
    /// `new` on the blocking pool. A call given up on meanwhile leaves no folder: it goes as the job's answer is dropped.
    async fn make(base: &Path) -> Result<Self, String> {
        let base = base.to_path_buf();
        file_work(move || Self::new(&base)).await?
    }
    /// The folder removed on the blocking pool (its files are some MB, one delete each); returns when it is gone.
    async fn put_away(self) {
        let _ = file_work(move || drop(self)).await;
    }
}
impl Drop for StageDir {
    fn drop(&mut self) {
        #[cfg(test)] crate::agents::proc::tests::note(&self.0, "remove");
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sanitize_stem(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if out.is_empty() { "render".into() } else { out }
}

fn find_focus_in_schematic_tree(root: &Path, refdes: &str, sheet_hint: Option<&str>) -> Option<(PathBuf, Bbox)> {
    let mut files = BTreeSet::new();
    collect_sch_files(root, 0, &mut files);
    let mut ordered: Vec<PathBuf> = files.into_iter().collect();
    if let Some(hint) = sheet_hint {
        let low = hint.to_ascii_lowercase();
        ordered.sort_by_key(|p| {
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            let m = stem == low || name == low || stem.contains(&low);
            (!m, p.clone())
        });
    } else {
        ordered.sort_by_key(|p| (p != root, p.clone()));
    }
    for f in ordered {
        if let Ok(bytes) = std::fs::read(&f) {
            if let Some(bb) = sch_refdes_bbox(&bytes, refdes) {
                return Some((f, bb));
            }
        }
    }
    None
}

fn select_exported_svgs(
    svgs: &[PathBuf],
    root_stem: &str,
    sheet: Option<&str>,
    auto_sheet: Option<&str>,
    pages_filtered: bool,
) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let available: Vec<String> = svgs
        .iter()
        .map(|p| {
            let s = p.file_stem().and_then(|x| x.to_str()).unwrap_or("").to_string();
            s.strip_prefix(&format!("{root_stem}-"))
                .unwrap_or(&s)
                .to_string()
        })
        .collect();

    if svgs.is_empty() {
        return Err("kicad-cli sch export svg produced no SVG files".into());
    }

    if pages_filtered {
        return Ok((vec![svgs[0].clone()], available));
    }

    let wanted = sheet.or(auto_sheet);
    let Some(w) = wanted else {
        let root_svg = format!("{root_stem}.svg");
        let picked = svgs
            .iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(root_svg.as_str()))
            .cloned()
            .unwrap_or_else(|| svgs[0].clone());
        return Ok((vec![picked], available));
    };

    if w.eq_ignore_ascii_case("all") {
        let picked: Vec<PathBuf> = svgs.iter().take(MAX_SHEETS_ALL).cloned().collect();
        return Ok((picked, available));
    }

    if let Ok(page_num) = w.parse::<usize>() {
        if page_num >= 1 && page_num <= svgs.len() {
            return Ok((vec![svgs[page_num - 1].clone()], available));
        }
    }

    let w_low = w.trim_end_matches(".kicad_sch").to_ascii_lowercase();
    let exact: Vec<PathBuf> = svgs
        .iter()
        .filter(|p| {
            let s = p.file_stem().and_then(|x| x.to_str()).unwrap_or("");
            let sub = s.strip_prefix(&format!("{root_stem}-")).unwrap_or(s);
            sub.eq_ignore_ascii_case(&w_low) || s.eq_ignore_ascii_case(&w_low)
        })
        .cloned()
        .collect();
    if !exact.is_empty() {
        return Ok((exact, available));
    }

    let partial: Vec<PathBuf> = svgs
        .iter()
        .filter(|p| {
            let s = p.file_stem().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            s.contains(&w_low)
        })
        .cloned()
        .collect();
    if !partial.is_empty() {
        return Ok((partial, available));
    }

    Err(format!(
        "sheet {w:?} did not match any exported schematic sheet (available: {})",
        available.join(", ")
    ))
}

const KILLED: &str = "kicad-cli was killed (signal 9) before it was done";
const KILLED_FOR_MEMORY: &str = "kicad-cli was killed for lack of memory";
/// SIGKILL, also as a shell that started the program passes it on.
fn killed(s: &std::process::ExitStatus) -> bool {
    #[cfg(unix)] if std::os::unix::process::ExitStatusExt::signal(s) == Some(9) { return true }
    cfg!(unix) && s.code() == Some(128 + 9)
}

async fn run_kicad_cli(cli: &str, args: &[String], config: Option<&Path>) -> Result<(), String> {
    if let Some(why) = super::deeplayers::args_refused(cli, args) { return Err(why) }
    let before = crate::memscope::own_kills();
    let out = run_local_with_dirs(Path::new(cli), args, false, None, config).await?;
    if !out.status.success() {
        if killed(&out.status) {
            let more = before.zip(tokio::task::spawn_blocking(crate::memscope::own_kills).await.ok().flatten()).is_some_and(|(a, b)| b > a);
            return Err(if more { KILLED_FOR_MEMORY.into() } else { format!("{KILLED}. That most often means that the computer ran out of memory") })
        }
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if msg.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            msg
        };
        return Err(format!(
            "kicad-cli exited with {}: {}",
            out.status.code().unwrap_or(-1),
            msg.chars().take(400).collect::<String>()
        ));
    }
    Ok(())
}

/// KiCad names plots by the sheet instance chain, not the source filename.
/// Match the entire chain so reused sheets and numeric --pages exports work.
fn plotted_sheet(path: &Path, stem: &str, target: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    if stem == target { return Some(bytes) }
    let dir = path.parent()?;
    for (name, file) in sch_subsheets(&bytes) {
        let child = format!("{stem}-{}", name.replace(['/', '\\'], "_"));
        if target.starts_with(&child) {
            if let Some(sheet) = plotted_sheet(&dir.join(file), &child, target) {
                return Some(sheet);
            }
        }
    }
    None
}

/// KiCad's export of a schematic (every sheet as an SVG) for the pictures of one call: exported once, and again only when one of its
/// files has changed since (`hash`: `content_hash_for`, taken before each picture).
#[derive(Default)]
pub(super) struct SheetExport(tokio::sync::Mutex<Option<(String, Arc<StageDir>)>>);
impl SheetExport {
    async fn at(&self, hash: &str, cli: &str, root_sch: &Path, cache_root: &Path) -> Result<Arc<StageDir>, String> {
        let mut kept = self.0.lock().await;
        if let Some((_, dir)) = kept.as_ref().filter(|(h, _)| h == hash) {
            return Ok(dir.clone());
        }
        // (made here, not on the blocking pool: the call's other pictures wait for this lock)
        let dir = Arc::new(StageDir::new(cache_root)?);
        make_svg_dir(&dir.0)?;
        export_sheets(cli, root_sch, None, &dir.0).await?;
        *kept = Some((hash.to_string(), dir.clone()));
        Ok(dir)
    }
}

/// Where `export_sheets` writes in its staging dir.
const SHEET_SVGS: &str = "sch_svg";

fn make_svg_dir(stage: &Path) -> Result<(), String> {
    let svg_dir = stage.join(SHEET_SVGS);
    #[cfg(test)] crate::agents::proc::tests::note(&svg_dir, "write");
    std::fs::create_dir_all(&svg_dir)
        .map_err(|e| format!("could not create {}: {e}", svg_dir.display()))
}

/// The schematic's sheets as SVGs from kicad-cli, all of them or one page, into `make_svg_dir`'s folder.
async fn export_sheets(cli: &str, root_sch: &Path, page: Option<&str>, stage: &Path) -> Result<(), String> {
    let svg_dir = stage.join(SHEET_SVGS);
    let mut args = vec![
        "sch".into(),
        "export".into(),
        "svg".into(),
        "-o".into(),
        svg_dir.to_string_lossy().into_owned(),
    ];
    if let Some(s) = page {
        args.push("--pages".into());
        args.push(s.to_string());
    }
    args.push(root_sch.to_string_lossy().into_owned());
    // Newer CLIs plot hops by default. Use a fresh profile so local editor
    // preferences cannot override Small when the project has no preference.
    run_kicad_cli(cli, &args, Some(&stage.join("config"))).await
}

/// `once`: the export the call's pictures share, with the hash of the files as they are now.
async fn render_schematic(
    cli: &str,
    path: &Path,
    params: &Params,
    out_dir: &Path,
    stage: &Path,
    once: Option<(&SheetExport, &str)>,
) -> Result<Value, String> {
    let (root_sch, auto_sheet) = resolve_root_schematic(path);
    let root_stem = root_sch
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("schematic");

    let mut effective_sheet = params.sheet.clone();
    let focus_bbox = match &params.focus {
        None => None,
        Some(Focus::Box(b)) => Some(b.expand(params.margin_mm.unwrap_or(0.0))),
        Some(Focus::Refdes(r)) => {
            let hint = effective_sheet.as_deref().or(auto_sheet.as_deref());
            let (matched_file, bb) = find_focus_in_schematic_tree(&root_sch, r, hint)
                .ok_or_else(|| format!("reference {r:?} was not found in {}", path.display()))?;
            if effective_sheet.is_none() && matched_file != root_sch {
                if let Some(fname) = matched_file.file_name().and_then(|n| n.to_str()) {
                    if let Ok(root_bytes) = crate::plat::read_file(&root_sch) {
                        if let Some((sname, _)) = sch_subsheets(&root_bytes).into_iter().find(|(_, f)| {
                            Path::new(f).file_name().and_then(|n| n.to_str()) == Some(fname)
                        }) {
                            effective_sheet = Some(sname);
                        }
                    }
                    if effective_sheet.is_none() {
                        effective_sheet = matched_file
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .map(str::to_string);
                    }
                }
            }
            Some(bb.expand(params.effective_margin_for_refdes()))
        }
    };

    let page = effective_sheet
        .as_deref()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()));
    let pages_filtered = page.is_some();
    let shared = match once {
        Some((export, hash)) if !pages_filtered => {
            Some(export.at(hash, cli, &root_sch, stage.parent().unwrap_or(stage)).await?)
        }
        _ => {
            let dir = stage.to_path_buf();
            file_work(move || make_svg_dir(&dir)).await??;
            export_sheets(cli, &root_sch, page, stage).await?;
            None
        }
    };
    let svg_dir = shared.as_ref().map_or(stage, |d| &d.0).join(SHEET_SVGS);

    let mut svgs: Vec<PathBuf> = std::fs::read_dir(&svg_dir)
        .map_err(|e| format!("could not read {}: {e}", svg_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
        })
        .collect();
    svgs.sort();

    let (selected, available) = select_exported_svgs(
        &svgs,
        root_stem,
        effective_sheet.as_deref(),
        auto_sheet.as_deref(),
        pages_filtered,
    )?;

    // Older CLIs export straight segments. Only replace whole M...L paths,
    // leaving the split lines and arcs of a native hop untouched.
    let settings = sibling_pro(&root_sch).and_then(|p| crate::plat::read_file(p).ok())
        .map(|pro| schematic::hops::Settings::from_project(&pro)).unwrap_or_default();
    let mut paths = Vec::with_capacity(selected.len());
    let mut first_dims = (0u32, 0u32);
    let mut final_vb = None;
    for (idx, svg_path) in selected.iter().enumerate() {
        // the sheet's text is some MB: read, changed and written off the async threads, so pictures drawn side by side do not wait here for each other
        let cropped_svg = stage.join(format!("crop_{idx}.svg"));
        let (from, to, root, stem) = (svg_path.clone(), cropped_svg.clone(), root_sch.clone(), root_stem.to_string());
        let vb = tokio::task::spawn_blocking(move || {
            let svg_text = std::fs::read_to_string(&from)
                .map_err(|e| format!("could not read {}: {e}", from.display()))?;
            let svg_text = if settings.enabled() {
                let name = from.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
                plotted_sheet(&root, &stem, name)
                    .and_then(|bytes| Some(schematic::hops::svg(&svg_text, &sexpr::forms(&bytes)?, settings)))
                    .unwrap_or(svg_text)
            } else { svg_text };
            let (rewritten, vb) = rewrite_svg_viewport(&svg_text, focus_bbox, false)?;
            std::fs::write(&to, rewritten.as_bytes())
                .map_err(|e| format!("could not write {}: {e}", to.display()))?;
            Ok::<_, String>(vb)
        })
        .await
        .map_err(|e| e.to_string())??;
        let (px_w, _) = target_pixel_size(vb, params.width, params.dpi);
        let stem = sanitize_stem(
            svg_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("schematic"),
        );
        let png_path = out_dir.join(format!("{stem}.png"));
        let dims = rasterize_svg_to_png(&cropped_svg, &png_path, px_w, vb, Path::new(cli).parent()).await?;
        if idx == 0 {
            first_dims = dims;
            final_vb = Some(vb);
        }
        paths.push(png_path.to_string_lossy().into_owned());
    }

    let mut meta = json!({
        "paths": paths,
        "width": first_dims.0,
        "height": first_dims.1,
        "kind": params.kind.as_str(),
        "cached": false,
    });
    if let Some(s) = effective_sheet.or(auto_sheet) {
        meta["sheet"] = json!(s);
    }
    if available.len() > 1 {
        meta["available_sheets"] = json!(available);
    }
    if focus_bbox.is_some() {
        if let Some(vb) = final_vb {
            meta["focus_bbox"] = vb.to_json();
        }
    }
    Ok(meta)
}

/// Compute the union bounding box across a list of footprint/symbol references in a board or schematic.
fn union_refdes_bbox(bytes: &[u8], kind: Kind, refs: &[String]) -> Option<Bbox> {
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    let mut found = false;
    for r in refs {
        let bb = match kind {
            Kind::Pcb => pcb_refdes_bbox(bytes, r),
            Kind::Schematic => sch_refdes_bbox(bytes, r),
            _ => None,
        };
        if let Some(b) = bb {
            x0 = x0.min(b.x_mm);
            y0 = y0.min(b.y_mm);
            x1 = x1.max(b.x_mm + b.w_mm);
            y1 = y1.max(b.y_mm + b.h_mm);
            found = true;
        }
    }
    found.then(|| Bbox {
        x_mm: x0,
        y_mm: y0,
        w_mm: (x1 - x0).max(0.5),
        h_mm: (y1 - y0).max(0.5),
    })
}

fn review_spec(params: &Params, rv: &ReviewViewSpec) -> Value {
    let mut refs = rv.footprints.clone();
    let focus = match &params.focus {
        Some(Focus::Box(b)) => format!("{},{},{},{}", b.x_mm, b.y_mm, b.x_mm + b.w_mm, b.y_mm + b.h_mm),
        Some(Focus::Refdes(r)) => {
            refs.push(r.clone());
            "auto".into()
        }
        None => rv.focus_mode.clone().unwrap_or_else(|| "auto".into()),
    };
    let callouts: Vec<_> = rv
        .callouts
        .iter()
        .map(|c| {
            let kind = if c["ref"].is_string() {
                "ref"
            } else if c["net"].is_string() {
                "net"
            } else {
                "xy"
            };
            json!({"kind":kind, "target":c[kind].as_str().unwrap_or(""), "label":c["label"],
            "x_mm":c["x"].as_f64().unwrap_or_default(), "y_mm":c["y"].as_f64().unwrap_or_default()})
        })
        .collect();
    json!({"nets":rv.nets, "refs":refs, "layers":rv.layers, "focus":focus, "callouts":callouts,
        "dim_others":if rv.dim_others {0.18} else {1.0}, "ratsnest":rv.show_ratsnest,
        "drc":rv.show_drc, "pad_nets":rv.show_pad_nets, "courtyards":rv.show_courtyards,
        "legend":rv.show_legend, "width":params.width.unwrap_or(DEFAULT_2D_WIDTH), "format":"png"})
}

/// Render the open document before consulting the disk cache. The revision and
/// PNG come from a single IPC response, including edits that have yet to save.
pub(super) async fn live_review(
    socket: &str,
    path: &str,
    params: &Params,
    rv: &ReviewViewSpec,
    cache: &Path,
) -> Result<Value, String> {
    let mut reply = super::blood::v2::as_client(
        socket,
        path,
        "RenderReviewView",
        json!({"spec":review_spec(params,rv)}),
        "hub:review".into(),
    )
    .await?;
    if reply["ok"] != true || reply["doc_id"] != path {
        return Err(reply["error"]
            .as_str()
            .unwrap_or("Unexpected live review document")
            .into());
    }
    let data = reply["png_base64"].take();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_str().ok_or("Missing review image")?)
        .map_err(|e| e.to_string())?;
    let (width, height) = png_dimensions(&bytes).ok_or("Invalid review PNG")?;
    let dir = cache.join(hex::encode(Sha256::digest(&bytes)));
    let png = dir.join("review.png");
    let to = png.clone();
    file_work(move || {
        #[cfg(test)] crate::agents::proc::tests::note(&to, "write");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if !to.exists() {
            let part = unique_part_path(&to, "part");
            std::fs::write(&part, bytes).map_err(|e| e.to_string())?;
            crate::plat::fs::rename(&part, &to).map_err(|e| e.to_string())?;
        }
        Ok::<_, String>(())
    })
    .await??;
    Ok(
        json!({"paths":[png],"width":width,"height":height,"renderer":"blood-live","kind":params.kind.as_str(),
        "cached":false,"seq":reply["seq"],"matched_nets":reply["matched_nets"],"matched_refs":reply["matched_refs"],
        "layers":reply["layers"],"bbox_mm":reply["bbox_mm"],"review_view":rv}),
    )
}

fn review_args(params: &Params, rv: &ReviewViewSpec) -> Option<Vec<String>> {
    let subcmd = match params.kind {
        Kind::Pcb => "pcb",
        Kind::Schematic => "sch",
        _ => return None,
    };
    let mut args = vec![subcmd.to_owned(), "render-view".to_owned()];
    for (flag, values) in [
        ("--nets", &rv.nets),
        ("--refs", &rv.footprints),
        ("--layers", &rv.layers),
    ] {
        if !values.is_empty() {
            args.extend([flag.to_owned(), values.join(",")]);
        }
    }
    let focus = match &params.focus {
        Some(Focus::Box(b)) => format!("{},{},{},{}", b.x_mm, b.y_mm, b.x_mm + b.w_mm, b.y_mm + b.h_mm),
        Some(Focus::Refdes(r)) => {
            args.extend(["--refs".into(), r.clone()]);
            "auto".into()
        }
        None => rv.focus_mode.clone().unwrap_or_else(|| "auto".into()),
    };
    args.extend([
        "--focus".into(),
        focus,
        "--width".into(),
        params.width.unwrap_or(DEFAULT_2D_WIDTH).to_string(),
        "--dim-others".into(),
        if rv.dim_others { "0.18" } else { "1" }.into(),
    ]);
    for (name, enabled) in [
        ("ratsnest", rv.show_ratsnest),
        ("pad-nets", rv.show_pad_nets),
        ("courtyards", rv.show_courtyards),
        ("legend", rv.show_legend),
    ] {
        args.push(if enabled {
            format!("--{name}")
        } else {
            format!("--no-{name}")
        });
    }
    if rv.show_drc {
        args.push("--drc".into());
    }
    for c in &rv.callouts {
        let label = c["label"].as_str()?;
        if let Some(r) = c["ref"].as_str() {
            args.extend(["--callout-ref".into(), format!("{r},{label}")]);
        } else if let Some(net) = c["net"].as_str() {
            args.extend(["--callout-net".into(), format!("{net},{label}")]);
        } else {
            args.extend([
                "--callout".into(),
                format!("{},{},{label}", c["x"].as_f64()?, c["y"].as_f64()?),
            ]);
        }
    }
    Some(args)
}

/// Older installations without render-view use the existing 2D fallback.
async fn try_render_blood_review_view(
    cli: &str,
    src: &Path,
    params: &Params,
    rv: &ReviewViewSpec,
    out_dir: &Path,
) -> Option<Value> {
    let mut args = review_args(params, rv)?;
    let stem = sanitize_stem(src.file_stem().and_then(|s| s.to_str()).unwrap_or("view"));
    let png_path = out_dir.join(format!("{stem}.{}.review.png", params.kind.as_str()));
    let part_path = unique_part_path(&png_path, "part.png");
    args.extend([
        "-o".into(),
        part_path.to_string_lossy().into_owned(),
        src.to_string_lossy().into_owned(),
    ]);
    let drawn = run_kicad_cli(cli, &args, None).await.is_ok();
    let to = png_path.clone();
    let dims = file_work(move || {
        #[cfg(test)] crate::agents::proc::tests::note(&part_path, "write");
        if !drawn {
            let _ = std::fs::remove_file(&part_path);
            return None;
        }
        let bytes = std::fs::read(&part_path).ok()?;
        let dims = png_dimensions(&bytes)?;
        if crate::plat::fs::rename(&part_path, &to).is_err() {
            let _ = std::fs::remove_file(&part_path);
            return None;
        }
        Some(dims)
    })
    .await
    .ok()??;
    Some(json!({
        "paths": [png_path.to_string_lossy()],
        "width": dims.0,
        "height": dims.1,
        "kind": params.kind.as_str(),
        "layers": rv.layers,
        "renderer": "blood-render-view",
        "review_view": rv,
        "cached": false,
    }))
}

async fn render_pcb_2d(
    cli: &str,
    path: &Path,
    params: &Params,
    out_dir: &Path,
    stage: &Path,
) -> Result<Value, String> {
    let focus_bbox = match &params.focus {
        None => None,
        Some(Focus::Box(b)) => Some(b.expand(params.margin_mm.unwrap_or(0.0))),
        Some(Focus::Refdes(r)) => {
            let pcb_bytes = crate::plat::read_file(path)
                .map_err(|e| format!("could not read {}: {e}", path.display()))?;
            let bb = pcb_refdes_bbox(&pcb_bytes, r)
                .ok_or_else(|| format!("footprint {r:?} was not found in {}", path.display()))?;
            Some(bb.expand(params.effective_margin_for_refdes()))
        }
    };

    let svg_path = stage.join("pcb.svg");
    let layers_csv = params.layers.join(",");
    let args = vec![
        "pcb".into(),
        "export".into(),
        "svg".into(),
        "--mode-single".into(),
        "--page-size-mode".into(),
        "2".into(),
        "--exclude-drawing-sheet".into(),
        "-l".into(),
        layers_csv,
        "-o".into(),
        svg_path.to_string_lossy().into_owned(),
        path.to_string_lossy().into_owned(),
    ];
    run_kicad_cli(cli, &args, None).await?;

    let cropped_svg = stage.join("pcb_crop.svg");
    let to = cropped_svg.clone();
    // some MB, as a sheet's
    let vb = file_work(move || {
        #[cfg(test)] crate::agents::proc::tests::note(&to, "write");
        let svg_text = std::fs::read_to_string(&svg_path)
            .map_err(|e| format!("could not read {}: {e}", svg_path.display()))?;
        let (rewritten, vb) = rewrite_svg_viewport(&svg_text, focus_bbox, true)?;
        std::fs::write(&to, rewritten.as_bytes())
            .map_err(|e| format!("could not write {}: {e}", to.display()))?;
        Ok::<_, String>(vb)
    })
    .await??;

    let (px_w, _) = target_pixel_size(vb, params.width, params.dpi);
    let stem = sanitize_stem(path.file_stem().and_then(|s| s.to_str()).unwrap_or("pcb"));
    let png_path = out_dir.join(format!("{stem}.pcb.png"));
    let (w, h) = rasterize_svg_to_png(&cropped_svg, &png_path, px_w, vb, Path::new(cli).parent()).await?;

    let mut meta = json!({
        "paths": [png_path.to_string_lossy()],
        "width": w,
        "height": h,
        "kind": params.kind.as_str(),
        "layers": params.layers,
        "cached": false,
    });
    if focus_bbox.is_some() {
        meta["focus_bbox"] = vb.to_json();
    }
    Ok(meta)
}

fn sexcrandr_shot_for_view(view: &str) -> &'static str {
    match view {
        "top" => "top",
        "bottom" => "bottom",
        "front" => "front",
        "back" => "back",
        "left" => "left",
        "right" => "right",
        "iso_bottom" => "hero_bottom",
        "iso" | _ => "hero",
    }
}

/// Prefer SexyRendr for 3D PCB renders when installed; return `None` to fall back to `kicad-cli pcb render`.
async fn try_render_pcb_3d_sexcrandr(
    hub: &Arc<Hub>,
    path: &Path,
    params: &Params,
    out_dir: &Path,
) -> Option<Value> {
    crate::agents::sexcrandr::runtime::probe(&hub.cfg.home)?;
    let project_dir = path.parent()?.to_string_lossy().into_owned();
    let pcb_str = path.to_string_lossy().into_owned();
    let stem = sanitize_stem(path.file_stem().and_then(|s| s.to_str()).unwrap_or("pcb"));
    let w = params.width.unwrap_or(DEFAULT_3D_WIDTH).clamp(200, 2400);
    let h = (w * 3 / 4).max(200);

    let mut paths = Vec::with_capacity(params.views.len());
    let mut first_dims = (w, h);
    let mut warning = Value::Null;
    let shots: Vec<&str> = params.views.iter().map(|v| sexcrandr_shot_for_view(v)).collect();
    let args = json!({"pcb": pcb_str, "width": w, "height": h, "mode": "pathtrace"});
    let photos = crate::agents::sexcrandr::photos(hub, &project_dir, &args, &shots).await?;
    for (idx, (view, (src_png, warn))) in params.views.iter().zip(photos).enumerate() {
        warning = warn;
        let bytes = std::fs::read(src_png).ok()?;
        let dims = png_dimensions(&bytes)?;
        let dst_png = out_dir.join(format!("{stem}.3d.{view}.png"));
        let part_path = unique_part_path(&dst_png, "part.png");
        std::fs::write(&part_path, &bytes).ok()?;
        if crate::plat::fs::rename(&part_path, &dst_png).is_err() {
            let _ = std::fs::remove_file(&part_path);
            return None;
        }
        if idx == 0 {
            first_dims = dims;
        }
        paths.push(dst_png.to_string_lossy().into_owned());
    }

    Some(json!({
        "paths": paths,
        "width": first_dims.0,
        "height": first_dims.1,
        "kind": params.kind.as_str(),
        "views": params.views,
        "renderer": "sexcrandr",
        "warning": warning,
        "cached": false,
    }))
}

/// 3D views drawn at once in this hub, whatever number of calls asked for them (each call may always draw one).
const MAX_VIEWS_AT_ONCE: usize = 4;
/// Memory (MB) left to the rest of the machine when a view starts beside another.
const VIEWS_KEEP_FREE_MB: u64 = 2048;

/// What a `kicad-cli pcb render` takes at its peak, in MB: 330 for a board file of 0.2 MB, 410 for 0.9, 950 for 5.2, 2720 for 21.7.
fn view_mb(board_bytes: u64) -> u64 {
    350 + board_bytes * 115 / (1 << 20)
}

fn gb(mb: u64) -> String { format!("{:.1} GB", mb as f64 / 1024.0) }
/// Why a 3D picture that takes `need` MB is not started at all: more than this computer could ever give it (`most`; None: not known). What is
/// free now does not count: it may be more in a minute, and the kernel can make room.
fn never_fits(need: u64, most: Option<u64>) -> Option<String> {
    let most = most.filter(|m| need > *m)?;
    Some(format!("not enough memory: a 3D picture of this board takes about {} and this computer has {} in all, so it was not started. A 2D picture (kind \"pcb\") takes far less", gb(need), gb(most)))
}

/// The cores, and the memory (MB) a new program can have; None: this system cannot say.
fn views_room() -> (usize, Option<u64>) {
    (std::thread::available_parallelism().map_or(1, |n| n.get()), super::mem::room_mb())
}

/// What one picture of a schematic takes while it is drawn, in MB, from the sizes of its files: the largest sheet's SVG in memory a few
/// times over and as a tree.
fn sheet_picture_mb(root_sch: &Path) -> u64 {
    let mut files = BTreeSet::new();
    collect_sch_files(root_sch, 0, &mut files);
    let most = files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).max().unwrap_or(0);
    SHEET_MB + most * SHEET_MB_PER_MB / (1 << 20)
}
const SHEET_MB: u64 = 60;
const SHEET_MB_PER_MB: u64 = 60;

/// The pictures of one `render` op, `asks` in order, each answered as `render_with` answers it, drawn side by side as far as the cores and
/// the memory allow: with two cores or little memory, one after another. A picture that fails says so in its place and stops no other.
pub(super) async fn render_together(hub: &Arc<Hub>, path: &str, asks: &[Value], once: &SheetExport) -> Vec<Result<(Value, bool), String>> {
    static SHEET_SEATS: Seats = Seats(std::sync::Mutex::new((0, 0)));
    let root = PathBuf::from(path);
    let mb = tokio::task::spawn_blocking(move || sheet_picture_mb(&root)).await.unwrap_or(1024);
    in_order(asks.len(), mb, &SHEET_SEATS, views_room, |i| render_with(hub, path, &asks[i], Some(once))).await
}

/// `draw(0..n)` through `side_by_side`, every answer kept in its place, an error too.
async fn in_order<T, F: std::future::Future<Output = T>>(
    n: usize,
    mb: u64,
    seats: &Seats,
    room: impl Fn() -> (usize, Option<u64>),
    draw: impl Fn(usize) -> F,
) -> Vec<T> {
    let done: Vec<std::sync::Mutex<Option<T>>> = (0..n).map(|_| std::sync::Mutex::new(None)).collect();
    let (done_in, draw) = (&done, &draw);
    let _ = side_by_side(n, mb, seats, room, |i| async move {
        let r = draw(i).await;
        *done_in[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        Ok(())
    })
    .await;
    done.into_iter().filter_map(|r| r.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
}

/// The views being drawn now: how many, and the memory they are expected to take together.
struct Seats(std::sync::Mutex<(usize, u64)>);
static VIEW_SEATS: Seats = Seats(std::sync::Mutex::new((0, 0)));
struct Seat<'a>(&'a Seats, u64);

impl Seats {
    /// A seat for one more view of `mb`. `first` (its call draws nothing else now) is always given one. Another needs a core beside one left
    /// for the rest of the machine, and memory: what the running views take is counted in full, since they may not have taken it yet.
    fn take(&self, mb: u64, first: bool, (cores, free): (usize, Option<u64>)) -> Option<Seat<'_>> {
        let mut now = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let fits = now.0 < cores.saturating_sub(1).min(MAX_VIEWS_AT_ONCE)
            && free.is_some_and(|f| f >= VIEWS_KEEP_FREE_MB + now.1 + mb);
        if !first && !fits {
            return None;
        }
        *now = (now.0 + 1, now.1 + mb);
        Some(Seat(self, mb))
    }
}
impl Drop for Seat<'_> {
    fn drop(&mut self) {
        let mut now = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
        *now = (now.0 - 1, now.1 - self.1);
    }
}

/// Run `draw(0..n)` side by side as far as `seats` allow, else one after another. When one fails that had company, the company is
/// stopped and what is missing is drawn again one at a time, in order: a call fails only where, and with the words, it would have
/// failed drawing one by one. Everything runs inside this future: dropping it stops it all.
async fn side_by_side<F: std::future::Future<Output = Result<(), String>>>(
    n: usize,
    mb: u64,
    seats: &Seats,
    room: impl Fn() -> (usize, Option<u64>),
    draw: impl Fn(usize) -> F,
) -> Result<(), String> {
    use futures_util::stream::{FuturesUnordered, StreamExt};
    let mut waiting: std::collections::VecDeque<usize> = (0..n).collect();
    let mut drawn = vec![false; n];
    let mut running = FuturesUnordered::new();
    let (mut company, mut one_by_one) = (false, false);
    loop {
        while let Some(&i) = waiting.front() {
            let first = running.is_empty();
            if one_by_one && !first {
                break;
            }
            let Some(seat) = seats.take(mb, first, room()) else { break };
            waiting.pop_front();
            company |= !first;
            let view = draw(i);
            running.push(async move {
                let _seat = seat;
                (i, view.await)
            });
        }
        match running.next().await {
            None => return Ok(()),
            Some((i, Ok(()))) => drawn[i] = true,
            Some((_, Err(e))) if one_by_one || !company => return Err(e),
            Some((_, Err(_))) => {
                running.clear();
                waiting = (0..n).filter(|i| !drawn[*i]).collect();
                one_by_one = true;
            }
        }
    }
}

/// A file being written: gone when dropped, unless it was renamed to its name.
struct PartFile(PathBuf);
impl Drop for PartFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The size of a finished picture; None: not there, or not a PNG.
fn picture_dims(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = Vec::with_capacity(24);
    std::fs::File::open(path).ok()?.take(24).read_to_end(&mut head).ok()?;
    png_dimensions(&head)
}

fn pcb_3d_args(view: &str, w: u32, h: u32, path: &Path, out: &Path) -> Vec<String> {
    let mut args = vec![
        "pcb".into(),
        "render".into(),
        "--width".into(),
        w.to_string(),
        "--height".into(),
        h.to_string(),
        "--background".into(),
        "opaque".into(),
        "--quality".into(),
        "basic".into(),
        "--use-board-stackup-colors".into(),
    ];
    match view {
        "top" => args.extend(["--side".into(), "top".into()]),
        "bottom" => args.extend(["--side".into(), "bottom".into()]),
        "iso" => args.extend([
            "--side".into(),
            "top".into(),
            "--rotate".into(),
            "-45,0,45".into(),
            "--perspective".into(),
        ]),
        "iso_bottom" => args.extend([
            "--side".into(),
            "bottom".into(),
            "--rotate".into(),
            "-45,0,45".into(),
            "--perspective".into(),
        ]),
        "front" => args.extend(["--side".into(), "front".into()]),
        "back" => args.extend(["--side".into(), "back".into()]),
        "left" => args.extend(["--side".into(), "left".into()]),
        "right" => args.extend(["--side".into(), "right".into()]),
        _ => unreachable!(),
    }
    args.extend([
        "-o".into(),
        out.to_string_lossy().into_owned(),
        path.to_string_lossy().into_owned(),
    ]);
    args
}

/// `view_dir`: the folder that keeps one view's picture, the same whatever other views were asked for with it.
async fn render_pcb_3d(
    cli: &str,
    path: &Path,
    params: &Params,
    out_dir: &Path,
    view_dir: &(dyn Fn(&str) -> PathBuf + Sync),
    seats: &Seats,
    room: &(dyn Fn() -> (usize, Option<u64>) + Sync),
) -> Result<Value, String> {
    let w = params.width.unwrap_or(DEFAULT_3D_WIDTH).clamp(200, 2400);
    let h = (w * 3 / 4).max(200);
    let stem = sanitize_stem(path.file_stem().and_then(|s| s.to_str()).unwrap_or("pcb"));

    let name = |view: &str| format!("{stem}.3d.{view}.png");
    let kept: Vec<PathBuf> = params.views.iter().map(|v| view_dir(v).join(name(v))).collect();
    let todo: Vec<usize> = (0..kept.len()).filter(|&i| picture_dims(&kept[i]).is_none()).collect();
    let mb = view_mb(std::fs::metadata(path).map_or(0, |m| m.len()));
    if let Some(why) = never_fits(mb, super::mem::most_mb()).filter(|_| !todo.is_empty()) { return Err(why) }
    side_by_side(todo.len(), mb, seats, room, |n| {
        let (view, png_path) = (&params.views[todo[n]], &kept[todo[n]]);
        async move {
            if let Some(dir) = png_path.parent() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("could not create cache dir {}: {e}", dir.display()))?;
            }
            let part = PartFile(unique_part_path(png_path, "part.png"));
            run_kicad_cli(cli, &pcb_3d_args(view, w, h, path, &part.0), None).await
                .map_err(|e| if e.starts_with(KILLED) || e == KILLED_FOR_MEMORY { format!("{e}. A 3D picture of this board takes about {}; a 2D picture (kind \"pcb\") takes far less", gb(mb)) } else { e })?;
            let bytes = std::fs::read(&part.0)
                .map_err(|e| format!("kicad-cli pcb render wrote no image: {e}"))?;
            png_dimensions(&bytes)
                .ok_or_else(|| "kicad-cli pcb render produced an invalid PNG".to_string())?;
            crate::plat::fs::rename(&part.0, png_path)
                .map_err(|e| format!("could not publish {}: {e}", png_path.display()))
        }
    })
    .await?;

    // The answer's pictures stay together in one folder, as links to the kept ones.
    let mut paths = Vec::with_capacity(kept.len());
    for (view, from) in params.views.iter().zip(&kept) {
        let png_path = out_dir.join(name(view));
        if *from != png_path {
            let part = PartFile(unique_part_path(&png_path, "part.png"));
            std::fs::hard_link(from, &part.0)
                .or_else(|_| std::fs::copy(from, &part.0).map(|_| ()))
                .and_then(|()| crate::plat::fs::rename(&part.0, &png_path))
                .map_err(|e| format!("could not publish {}: {e}", png_path.display()))?;
        }
        paths.push(png_path.to_string_lossy().into_owned());
    }
    let first_dims = kept.first().and_then(|p| picture_dims(p)).unwrap_or((w, h));

    Ok(json!({
        "paths": paths,
        "width": first_dims.0,
        "height": first_dims.1,
        "kind": params.kind.as_str(),
        "views": params.views,
        "cached": todo.is_empty(),
    }))
}

/// The model files viewer_render draws: what the hub's own mesher reads (STEP, GLB, STL), and SolidCraft's designs, which only
/// `solidcraft-cli` draws.
fn mech_ext(low: &str) -> bool {
    low.ends_with(".glb") || crate::solidcraft::cli_reads(low)
}

/// A model's views from `solidcraft-cli` (its kernel's own faces and edges), for the files it reads when it is on this
/// machine. None: not tried, or it failed (said on stderr) and the hub's own mesher draws the file, where it can.
async fn render_mech_cli(home: &Path, path: &Path, params: &Params, out_dir: &Path) -> Option<Value> {
    let path_str = path.to_string_lossy();
    if !crate::solidcraft::cli_reads(&path_str) { return None }
    let cli = crate::solidcraft::runtime::cli_path()?;
    let w = params.width.unwrap_or(DEFAULT_3D_WIDTH).clamp(200, 2400);
    let h = (w * 3 / 4).max(200);
    let stem = sanitize_stem(path.file_stem().and_then(|s| s.to_str()).unwrap_or("model"));
    if !crate::copy::on() { let _ = crate::solidcraft::embed::seed_settings(home); }
    let env = crate::solidcraft::embed::data_env(home);
    match crate::solidcraft::render::views(&cli, &env, path, out_dir, &stem, &params.views, w, h).await {
        Ok(paths) => Some(json!({"paths": paths, "width": w, "height": h, "kind": Kind::Mech.as_str(), "views": params.views, "cached": false, "renderer": "solidcraft"})),
        Err(why) => { eprintln!("viewer_render: solidcraft-cli could not draw {path_str}: {why}"); None }
    }
}

async fn render_mech(
    home: &Path,
    path: &Path,
    params: &Params,
    out_dir: &Path,
) -> Result<Value, String> {
    if let Some(done) = render_mech_cli(home, path, params, out_dir).await { return Ok(done) }
    if crate::solidcraft::is_design(&path.to_string_lossy()) {
        return Err(format!("{} is a SolidCraft design: drawing it needs SolidCraft on this computer (Settings, Editors installs it)", path.display()));
    }
    let home = home.to_path_buf();
    let path_str = path.to_string_lossy().into_owned();
    let out_dir = out_dir.to_path_buf();
    let views = params.views.clone();
    let w = params.width.unwrap_or(DEFAULT_3D_WIDTH).clamp(200, 2400);
    let h = (w * 3 / 4).max(200);

    tokio::task::spawn_blocking(move || {
        let tools = super::stepglb::machine(&home);
        let ts = render::load_tris(&path_str, &super::stepglb::cache_dir(), &tools)?;
        let (lo, hi) = super::mesh::bounds(&ts);
        let cam = super::mesh::fit(lo, hi);
        let stem = sanitize_stem(
            Path::new(&path_str)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("model"),
        );

        let mut paths = Vec::with_capacity(views.len());
        for view in &views {
            let (yaw, pitch) = match view.as_str() {
                "iso" => (0.785398f32, 0.61548f32),
                "front" => (0.0, 0.0),
                "back" => (std::f32::consts::PI, 0.0),
                "top" => (0.0, 1.570796),
                "bottom" => (0.0, -1.570796),
                "right" => (1.570796, 0.0),
                "left" => (-1.570796, 0.0),
                _ => unreachable!(),
            };
            let rgb = super::mesh::render(w, h, &ts, &cam.face(yaw, pitch), super::mesh::GROUND);
            let png_bytes = super::png::rgb(&rgb, w, h);
            let png_path = out_dir.join(format!("{stem}.{view}.png"));
            let part_path = unique_part_path(&png_path, "part");
            std::fs::write(&part_path, &png_bytes)
                .map_err(|e| format!("could not write {}: {e}", part_path.display()))?;
            if let Err(e) = crate::plat::fs::rename(&part_path, &png_path) {
                let _ = std::fs::remove_file(&part_path);
                return Err(format!("could not publish {}: {e}", png_path.display()));
            }
            paths.push(png_path.to_string_lossy().into_owned());
        }

        Ok(json!({
            "paths": paths,
            "width": w,
            "height": h,
            "kind": Kind::Mech.as_str(),
            "views": views,
            "cached": false,
        }))
    })
    .await
    .map_err(|e| format!("mech render task failed: {e}"))?
}

fn read_cached_meta(meta_path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(meta_path).ok()?;
    let mut v: Value = serde_json::from_str(&text).ok()?;
    let arr = v.get("paths")?.as_array()?;
    if arr.is_empty() {
        return None;
    }
    for p in arr {
        let s = p.as_str()?;
        let meta = std::fs::metadata(s).ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
    }
    v["cached"] = json!(true);
    Some(v)
}

pub fn build_mcp_content(mut meta: Value, inline: bool) -> (bool, Value) {
    let paths: Vec<String> = meta
        .get("paths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect();

    let mut image_blocks = Vec::new();
    let mut inline_count = 0usize;
    let mut omitted = 0usize;
    let mut total_bytes = 0usize;

    if inline {
        for p in &paths {
            if image_blocks.len() >= MAX_INLINE_IMAGES {
                omitted += 1;
                continue;
            }
            match std::fs::read(p) {
                Ok(bytes) => {
                    if bytes.len() > MAX_SINGLE_INLINE_BYTES
                        || total_bytes + bytes.len() > MAX_INLINE_BYTES
                    {
                        omitted += 1;
                        continue;
                    }
                    total_bytes += bytes.len();
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    image_blocks.push(json!({
                        "type": "image",
                        "data": b64,
                        "mimeType": "image/png",
                    }));
                    inline_count += 1;
                }
                Err(_) => {
                    omitted += 1;
                }
            }
        }
    } else {
        omitted = paths.len();
    }

    if let Some(o) = meta.as_object_mut() {
        o.insert("images".into(), json!(inline_count));
        if omitted > 0 && inline {
            o.insert("inline_omitted".into(), json!(omitted));
        }
    }

    let mut blocks = vec![json!({
        "type": "text",
        "text": meta.to_string(),
    })];
    blocks.extend(image_blocks);
    (true, json!({ "$content": blocks }))
}

/// Execute `viewer_render` for the given resolved path and JSON arguments.
pub async fn call(hub: &Arc<Hub>, path: &str, a: &Value) -> (bool, Value) {
    match render_inner(hub, path, a).await {
        Ok((meta, inline)) => build_mcp_content(meta, inline),
        Err(e) => (false, json!({ "error": e })),
    }
}

/// Core render helper returning `(metadata_json, inline_flag)`.
pub async fn render_inner(hub: &Arc<Hub>, path: &str, a: &Value) -> Result<(Value, bool), String> {
    render_with(hub, path, a, None).await
}

/// `render_inner` for one of several pictures of a call, which share the schematic's export.
pub(super) async fn render_with(hub: &Arc<Hub>, path: &str, a: &Value, once: Option<&SheetExport>) -> Result<(Value, bool), String> {
    if path.trim().is_empty() {
        return Err("path is required".into());
    }
    if !crate::plat::fs::is_abs(path) {
        return Err(format!("path must be absolute: {path}"));
    }
    let src = Path::new(path);
    if !src.is_file() {
        return Err(format!("file does not exist: {path}"));
    }

    let mut params = Params::parse(path, a)?;
    let has_sexcrandr = params.kind == Kind::Pcb3d
        && crate::agents::sexcrandr::runtime::probe(&hub.cfg.home).is_some();
    let cli_env = if matches!(params.kind, Kind::Schematic | Kind::Pcb)
        || (params.kind == Kind::Pcb3d && !has_sexcrandr)
    {
        let rt = super::ipc::runtime(hub).await;
        if rt.cli.is_empty() {
            return Err("KiCad CLI (kicad-cli) is not installed on this machine".into());
        }
        Some(rt)
    } else if params.kind == Kind::Pcb3d {
        let rt = super::ipc::runtime(hub).await;
        (!rt.cli.is_empty()).then_some(rt)
    } else {
        None
    };

    if let Some(rv) = params.review_view.as_ref().filter(|_| matches!(params.kind,Kind::Pcb|Kind::Schematic)) {
        let file = src.canonicalize().map_err(|e|e.to_string())?;
        let path = file.to_str().ok_or("Invalid review path")?;
        if let Some(socket) = super::review_focus::socket(hub,path).await {
            let docs = super::blood::v2::as_client(&socket,path,"ListDocuments",json!({}),"hub:review".into()).await?;
            if docs["documents"].as_array().is_some_and(|ds| ds.iter().any(|d| d["doc_id"] == path || d["path"] == path)) {
                let cache = hub.cfg.home.join("cache/viewer-render");
                return live_review(&socket,path,&params,rv,&cache).await.map(|m|(m,params.inline));
            }
        }
    }
    let hash_src = if params.kind == Kind::Schematic {
        let (root_sch, auto_sheet) = resolve_root_schematic(src);
        if params.sheet.is_none() {
            params.sheet = auto_sheet;
        }
        root_sch
    } else {
        src.to_path_buf()
    };
    let chash = content_hash_for(&hash_src, params.kind)?;
    let mut made_with = cli_env.as_ref().map(|r| r.version.clone()).unwrap_or_default();
    // A picture made before a 3D model folder was found is made again with it.
    if let Some(rt) = cli_env.as_ref().filter(|_| params.kind == Kind::Pcb3d) {
        for (k, v) in super::blood::model_env(&rt.cli) {
            made_with.push_str(&format!("\n{k}={v}"));
        }
    }
    let mut key = cache_key(&chash, &made_with, &params);
    // which way drew it; with the built-in one off, the name the kept picture always had
    if matches!(params.kind, Kind::Schematic | Kind::Pcb) && svgpic::on() {
        key.push_str("-b1");
    }

    let cache_root = hub.cfg.home.join("cache").join("viewer-render");
    let out_dir = cache_root.join(&key);
    let meta_path = out_dir.join("meta.json");

    if let Some(cached) = read_cached_meta(&meta_path) {
        return Ok((cached, params.inline));
    }

    let dir = out_dir.clone();
    file_work(move || {
        #[cfg(test)] crate::agents::proc::tests::note(&dir, "write");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("could not create cache dir {}: {e}", dir.display()))
    })
    .await??;

    let meta = match params.kind {
        Kind::Schematic => {
            let rt = cli_env.as_ref().unwrap();
            let stage = StageDir::make(&cache_root).await?;
            let made = async { Ok::<Value, String>(if let Some(rv) = params.review_view.clone() {
                if let Some(m) = try_render_blood_review_view(&rt.cli, src, &params, &rv, &out_dir).await {
                    m
                } else {
                    let mut fallback = params.clone();
                    if fallback.focus.is_none() && rv.focus_mode.as_deref() != Some("board") && !rv.footprints.is_empty() {
                        if let Ok(bytes) = std::fs::read(&hash_src) {
                            if let Some(bb) = union_refdes_bbox(&bytes, Kind::Schematic, &rv.footprints) {
                                fallback.focus = Some(Focus::Box(bb.expand(fallback.effective_margin_for_refdes())));
                            }
                        }
                    }
                    let mut m = render_schematic(&rt.cli, &hash_src, &fallback, &out_dir, &stage.0, None).await?;
                    m["review_view"] = json!(rv);
                    m["review_renderer"] = json!("fallback-2d");
                    m
                }
            } else {
                render_schematic(&rt.cli, &hash_src, &params, &out_dir, &stage.0, once.map(|o| (o, chash.as_str()))).await?
            }) }.await;
            stage.put_away().await; // before the answer, and after a picture that failed too
            made?
        }
        Kind::Pcb => {
            let rt = cli_env.as_ref().unwrap();
            let stage = StageDir::make(&cache_root).await?;
            let made = async { Ok::<Value, String>(if let Some(rv) = params.review_view.clone() {
                if let Some(m) = try_render_blood_review_view(&rt.cli, src, &params, &rv, &out_dir).await {
                    m
                } else {
                    let mut fallback = params.clone();
                    if !rv.layers.is_empty() {
                        fallback.layers = rv.layers.clone();
                    }
                    if fallback.focus.is_none() && rv.focus_mode.as_deref() != Some("board") && !rv.footprints.is_empty() {
                        if let Ok(bytes) = std::fs::read(src) {
                            if let Some(bb) = union_refdes_bbox(&bytes, Kind::Pcb, &rv.footprints) {
                                fallback.focus = Some(Focus::Box(bb.expand(fallback.effective_margin_for_refdes())));
                            }
                        }
                    }
                    let mut m = render_pcb_2d(&rt.cli, src, &fallback, &out_dir, &stage.0).await?;
                    m["review_view"] = json!(rv);
                    m["review_renderer"] = json!("fallback-2d");
                    m
                }
            } else {
                render_pcb_2d(&rt.cli, src, &params, &out_dir, &stage.0).await?
            }) }.await;
            stage.put_away().await; // before the answer, and after a picture that failed too
            made?
        }
        Kind::Pcb3d => {
            if let Some(meta) = try_render_pcb_3d_sexcrandr(hub, src, &params, &out_dir).await {
                meta
            } else {
                let rt = cli_env
                    .as_ref()
                    .ok_or_else(|| "SexyRendr failed and KiCad CLI (kicad-cli) is not installed".to_string())?;
                let view_dir = |view: &str| {
                    let one = Params { views: vec![view.to_string()], ..params.clone() };
                    cache_root.join(cache_key(&chash, &made_with, &one))
                };
                render_pcb_3d(&rt.cli, src, &params, &out_dir, &view_dir, &VIEW_SEATS, &views_room).await?
            }
        }
        Kind::Mech => render_mech(&hub.cfg.home, src, &params, &out_dir).await?,
    };

    let text = meta.to_string();
    let _ = file_work(move || {
        let meta_part = unique_part_path(&meta_path, "part");
        #[cfg(test)] crate::agents::proc::tests::note(&meta_part, "write");
        if std::fs::write(&meta_part, text).is_ok() {
            let _ = crate::plat::fs::rename(&meta_part, &meta_path);
        }
    })
    .await;

    Ok((meta, params.inline))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires BACKPLANE_KICAD_BLOOD and BLOOD_TEST_BOARD"]
    async fn review_view_native_png() {
        let path = std::env::var("BLOOD_TEST_BOARD").unwrap();
        let env = super::super::blood::runtime().await.unwrap();
        let out = crate::plat::tmp::dir("review");
        let p = Params::parse(
            &path,
            &json!({"review_view":{"nets":["GND"],"footprints":["U1"],
            "callouts":[{"ref":"U1","label":"Check escape"}],"show_ratsnest":true}}),
        )
        .unwrap();
        let result =
            try_render_blood_review_view(&env.cli, Path::new(&path), &p, p.review_view.as_ref().unwrap(), &out)
                .await
                .expect("native review PNG");
        assert_eq!(result["renderer"], "blood-render-view");
        assert!(result["width"].as_u64().unwrap() >= 200);
        println!("Native review PNG: {} x {}", result["width"], result["height"]);
    }

    #[test]
    fn review_view_cli_flags() {
        let p = Params::parse(
            "/boards/b.kicad_pcb",
            &json!({"review_view":{
            "footprints":["U3"],"focus":{"x_mm":1,"y_mm":2,"w_mm":3,"h_mm":4},
            "callouts":[{"net":"GND","label":"Return path"},{"x":2,"y":3,"label":"Check via"}]}}),
        )
        .unwrap();
        let args = review_args(&p, p.review_view.as_ref().unwrap()).unwrap();
        for expected in [
            ["--refs", "U3"],
            ["--focus", "1,2,4,6"],
            ["--callout-net", "GND,Return path"],
            ["--callout", "2,3,Check via"],
        ] {
            assert!(args.windows(2).any(|w| w == expected), "{args:?}");
        }
    }

    #[test]
    fn review_view_parses_and_varies_cache_key_and_computes_union_bbox() {
        let a = json!({
            "nets": ["+3V3", "GND"],
            "footprints": ["U1", "R1"],
            "dim_others": true,
            "show_ratsnest": true,
            "show_legend": true,
            "focus": "auto",
            "callouts": [{"ref": "U1", "label": "Check decoupling"}],
            "sync_editor": true,
        });
        let p1 = Params::parse("/tmp/b.kicad_pcb", &a).expect("review_view parses");
        let rv = p1.review_view.as_ref().expect("review_view present");
        assert_eq!(rv.nets, vec!["+3V3", "GND"]);
        assert_eq!(rv.footprints, vec!["U1", "R1"]);
        assert!(rv.dim_others && rv.show_ratsnest && rv.show_legend && rv.sync_editor);
        assert_eq!(rv.focus_mode.as_deref(), Some("auto"));
        assert!(p1.focus.is_none());

        let p2 = Params::parse("/tmp/b.kicad_pcb", &json!({})).expect("plain params");
        assert_ne!(cache_key("abc", "10.0", &p1), cache_key("abc", "10.0", &p2));

        let pcb = include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb");
        let u1 = pcb_refdes_bbox(pcb, "U1").expect("U1");
        let r1 = pcb_refdes_bbox(pcb, "R1").expect("R1");
        let u = union_refdes_bbox(pcb, Kind::Pcb, &["U1".into(), "R1".into()]).expect("union");
        assert!(u.x_mm <= u1.x_mm.min(r1.x_mm) + 1e-6);
        assert!(u.x_mm + u.w_mm >= (u1.x_mm + u1.w_mm).max(r1.x_mm + r1.w_mm) - 1e-6);
    }

    #[test]
    fn sexcrandr_shot_mapping_covers_all_pcb3d_views() {
        assert_eq!(sexcrandr_shot_for_view("iso"), "hero");
        assert_eq!(sexcrandr_shot_for_view("top"), "top");
        assert_eq!(sexcrandr_shot_for_view("bottom"), "bottom");
        assert_eq!(sexcrandr_shot_for_view("iso_bottom"), "hero_bottom");
        assert_eq!(sexcrandr_shot_for_view("front"), "front");
        assert_eq!(sexcrandr_shot_for_view("right"), "right");
    }

    #[test]
    fn pcb_and_sch_refdes_bbox_extract_from_real_and_10_99_fixtures() {
        let pcb = include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb");
        let u1 = pcb_refdes_bbox(pcb, "U1").expect("U1 in ecc83-pp.kicad_pcb");
        assert!(u1.w_mm > 5.0 && u1.h_mm > 5.0, "{u1:?}");
        assert!(pcb_refdes_bbox(pcb, "u1").is_some());
        assert!(pcb_refdes_bbox(pcb, "NONEXISTENT_REF").is_none());

        // KiCad 10.99 transform syntax
        let k10 = br#"(kicad_pcb (footprint "R_0603" (layer "F.Cu") (transform (translate 50 30) (rotate 0)) (property "Reference" "R42") (pad "1" smd rect (at -0.8 0) (size 0.8 0.9) (layers "F.Cu")) (pad "2" smd rect (at 0.8 0) (size 0.8 0.9) (layers "F.Cu"))))"#;
        let r42 = pcb_refdes_bbox(k10, "R42").expect("R42 bbox");
        assert!((r42.x_mm - 48.8).abs() < 0.05 && (r42.w_mm - 2.4).abs() < 0.05, "{r42:?}");

        let sch = include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        let r1 = sch_refdes_bbox(sch, "R1").expect("R1 in ecc83-pp.kicad_sch");
        assert!(r1.w_mm > 1.0 && r1.h_mm > 1.0, "{r1:?}");
        // Multi-unit symbol U1 (units U1A, U1B, U1C)
        let u1_sch = sch_refdes_bbox(sch, "U1").expect("U1 multi-unit in ecc83-pp.kicad_sch");
        let u1a_sch = sch_refdes_bbox(sch, "U1A").expect("U1A unit in ecc83-pp.kicad_sch");
        assert!(u1_sch.w_mm >= u1a_sch.w_mm, "{u1_sch:?} vs {u1a_sch:?}");

        let hier = include_bytes!("../../../../test/files/fixtures/plot/complex_hierarchy.kicad_sch");
        let subs = sch_subsheets(hier);
        assert!(subs.iter().any(|(n, f)| n == "ampli_ht_vertical" && f == "ampli_ht.kicad_sch"), "{subs:?}");
    }

    #[test]
    fn raster_error_lists_converters_whether_or_not_any_was_tried() {
        let none = raster_error(&[], "");
        assert!(none.starts_with("no SVG-to-PNG converter found\n"), "{none}");
        for expected in [
            "rsvg-convert (librsvg)",
            "resvg",
            "CairoSVG for Python 3",
            "Inkscape",
            "ImageMagick",
            "PATH",
        ] {
            assert!(none.contains(expected), "missing {expected:?} in: {none}");
        }

        let tried = vec!["python3(cairosvg)".to_string()];
        let last = "python3(cairosvg) exited with 1: ModuleNotFoundError: No module named 'cairosvg'";
        let failed = raster_error(&tried, last);
        assert!(
            failed.starts_with("SVG-to-PNG rasterization failed (tried python3(cairosvg)): "),
            "{failed}"
        );
        assert!(failed.contains(last), "{failed}");
        for expected in [
            "rsvg-convert (librsvg)",
            "resvg",
            "CairoSVG for Python 3",
            "Inkscape",
            "ImageMagick",
        ] {
            assert!(failed.contains(expected), "missing {expected:?} in: {failed}");
        }

        let multi = raster_error(&["python3(cairosvg)".into(), "convert".into()], "convert exited with 1: err");
        assert!(multi.contains("(tried python3(cairosvg), convert)"), "{multi}");
    }

    #[tokio::test]
    async fn schematics_and_boards_are_drawn_in_the_hub_before_any_converter() {
        let dir = crate::plat::tmp::dir("vrender-builtin");
        let (svg, png) = (dir.join("a.svg"), dir.join("a.png"));
        let vb = Bbox { x_mm: 0.0, y_mm: 0.0, w_mm: 20.0, h_mm: 10.0 };
        let page = |inner: &str| format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20mm\" height=\"10mm\" viewBox=\"0 0 20 10\"><rect width=\"20\" height=\"10\" fill=\"#eeeeee\"/><path d=\"M1 1 L19 9\" stroke=\"#008800\" stroke-width=\"0.15\"/>{inner}</svg>");
        std::fs::write(&svg, page("")).unwrap();
        assert_eq!(rasterize_svg_to_png(&svg, &png, 800, vb, None).await, Ok((800, 400)));
        // byte for byte the hub's own picture: no converter on the PATH made it
        assert_eq!(std::fs::read(&png).unwrap(), svgpic::png(&page(""), 800).unwrap().0);
        // what it leaves to the converters: drawn by one of them, or an error that names what was tried
        std::fs::write(&svg, page("<text x=\"2\" y=\"5\">R1</text>")).unwrap();
        if let Err(e) = rasterize_svg_to_png(&svg, &png, 800, vb, None).await {
            assert!(e.contains("(tried built-in") && e.contains("draws schematics and 2D boards itself") && e.contains("rsvg-convert"), "{e}");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "a part file was left");
    }

    #[test]
    fn clip_raster_output_handles_head_tail_and_multibyte_utf8() {
        assert_eq!(clip_raster_output("", 10, false), "");
        assert_eq!(clip_raster_output("", 10, true), "");
        assert_eq!(clip_raster_output("abcdef", 0, false), "");
        assert_eq!(clip_raster_output("abcdef", 0, true), "");
        assert_eq!(clip_raster_output("abc", 3, false), "abc");
        assert_eq!(clip_raster_output("abc", 3, true), "abc");
        assert_eq!(clip_raster_output("abc", 10, false), "abc");
        assert_eq!(clip_raster_output("abc", 10, true), "abc");
        assert_eq!(clip_raster_output("abcdef", 3, false), "abc");
        assert_eq!(clip_raster_output("abcdef", 3, true), "def");

        // Multi-byte UTF-8: 2-byte ('é'), 3-byte ('日'/'本'/'語'), 4-byte ('🚀').
        let utf8 = "aé🚀b日本語";
        assert_eq!(clip_raster_output(utf8, 3, false), "aé🚀");
        assert_eq!(clip_raster_output(utf8, 3, true), "日本語");
        assert_eq!(clip_raster_output(utf8, 5, true), "🚀b日本語");
        assert_eq!(clip_raster_output(utf8, 7, true), utf8);
        assert_eq!(clip_raster_output(utf8, 8, true), utf8);
    }

    #[test]
    fn format_raster_exit_error_keeps_tail_for_cairosvg_and_head_for_others() {
        // Long Python traceback with multi-byte UTF-8 path characters before the exception line.
        let padding = "café/日本語/".repeat(40);
        let tb = format!(
            "Traceback (most recent call last):\n  File \"/{padding}script.py\", line 1, in <module>\n    import cairosvg\nModuleNotFoundError: No module named 'cairosvg'\n"
        );
        assert!(tb.chars().count() > RASTER_ERR_MAX_CHARS);

        for label in ["python3(cairosvg)", "python(cairosvg)"] {
            let err = format_raster_exit_error(label, Some(1), tb.as_bytes(), b"");
            assert!(err.starts_with(&format!("{label} exited with 1: ")), "{err}");
            assert!(
                err.contains("ModuleNotFoundError: No module named 'cairosvg'"),
                "python tail should keep exception: {err}"
            );
            assert!(
                !err.contains("Traceback (most recent call last):"),
                "python tail should drop leading traceback header: {err}"
            );
            let snippet = err.split_once(": ").unwrap().1;
            assert_eq!(snippet.chars().count(), RASTER_ERR_MAX_CHARS);
        }

        // Non-Python converters keep the leading characters.
        let rsvg_msg = format!("HEAD_CAUSE: {}", "é".repeat(400));
        let err = format_raster_exit_error("rsvg-convert", Some(2), rsvg_msg.as_bytes(), b"");
        assert!(err.starts_with("rsvg-convert exited with 2: HEAD_CAUSE: "), "{err}");
        let snippet = err.split_once(": ").unwrap().1;
        assert_eq!(snippet.chars().count(), RASTER_ERR_MAX_CHARS);

        // Falls back to stdout when stderr is empty/whitespace, and uses -1 when code is None.
        let fallback = format_raster_exit_error("resvg", None, b"  \n ", b"  bad svg input \n");
        assert_eq!(fallback, "resvg exited with -1: bad svg input");
    }

    #[test]
    fn a_view_beside_another_needs_a_core_and_memory_that_the_running_ones_have_not_claimed() {
        let s = Seats(std::sync::Mutex::new((0, 0)));
        let short = [(1, Some(1 << 20)), (2, Some(1 << 20)), (32, Some(0)), (32, Some(VIEWS_KEEP_FREE_MB + 799)), (32, None)];
        // a call's only view is always drawn, whatever the machine
        for room in short {
            assert!(s.take(400, true, room).is_some(), "{room:?}");
        }
        let a = s.take(400, true, (32, Some(0))).unwrap();
        for room in short {
            assert!(s.take(400, false, room).is_none(), "{room:?}");
        }
        let b = s.take(400, false, (32, Some(VIEWS_KEEP_FREE_MB + 800))).expect("room for one more");
        assert!(s.take(400, false, (32, Some(VIEWS_KEEP_FREE_MB + 800))).is_none(), "the memory two views will take is claimed");
        // four in all, another call's views included; that call still gets its one
        let c = (s.take(400, false, (32, Some(1 << 20))).unwrap(), s.take(400, false, (32, Some(1 << 20))).unwrap());
        assert!(s.take(400, false, (32, Some(1 << 20))).is_none());
        let d = s.take(400, true, (32, Some(1 << 20)));
        assert!(d.is_some());
        drop((a, b, c, d));
        assert_eq!(*s.0.lock().unwrap(), (0, 0));
        assert_eq!([0, 5 << 20, 21 << 20].map(view_mb), [350, 925, 2765]);
    }

    /// A picture's files are made, put in place and removed on the blocking pool; its staging folder is gone with the answer, also when
    /// KiCad failed, and goes when the call is given up on.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_pictures_files_are_never_touched_on_a_hub_worker() {
        let tmp = crate::plat::tmp::dir("vrender-pool");
        let d = tmp.path();
        let (home, bin) = (d.join("hub"), d.join("kicad/bin"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(d.join("kicad/manifest.json"), "{\"version\":\"99.99.0-test\"}").unwrap();
        let cli = bin.join("kicad-cli");
        crate::plat::tmp::exe(&cli, format!(r##"#!/bin/sh
D='{}'
[ "$1" = --version ] && {{ echo 10.0.9; exit 0; }}
[ -e "$D/fail" ] && exit 3
[ -e "$D/hang" ] && {{ echo up > "$D/up"; exec sleep 5; }}
while [ $# -gt 1 ]; do case $1 in -o) out=$2;; esac; shift; done
[ -d "$out" ] && out="$out/a.svg"
printf '<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect x="0" y="0" width="50" height="100" fill="#000000"/></svg>' > "$out"
"##, d.display()));
        let (sch, pcb) = (d.join("a.kicad_sch"), d.join("a.kicad_pcb"));
        std::fs::write(&sch, "(kicad_sch)").unwrap();
        std::fs::write(&pcb, "(kicad_pcb)").unwrap();
        let cfg = crate::hub::Cfg { home: home.clone(), version: "0.0.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        hub.commit(&json!({"$":"SettingSet","key":"kicad.path","value":cli.to_string_lossy(),"at":1})).await.unwrap();
        let cache = home.join("cache/viewer-render");
        let stages = || std::fs::read_dir(&cache).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-")).count();
        let parts = || std::fs::read_dir(&cache).unwrap().flatten().flat_map(|e| std::fs::read_dir(e.path()).unwrap().flatten().collect::<Vec<_>>()).filter(|e| e.file_name().to_string_lossy().contains(".part")).count();
        let touched = || crate::agents::proc::tests::touched(&cache);
        let ask = |width: u32| json!({"width": width});
        for (path, seen) in [(&sch, (5, 1, 0)), (&pcb, (10, 2, 0))] {
            let (m, _) = render_inner(&hub, &path.to_string_lossy(), &ask(300)).await.unwrap();
            assert!(png_dimensions(&std::fs::read(m["paths"][0].as_str().unwrap()).unwrap()).is_some());
            assert_eq!((touched(), stages(), parts()), (seen, 0, 0), "{}", path.display());
            assert_eq!(render_inner(&hub, &path.to_string_lossy(), &ask(300)).await.unwrap().0["cached"], true, "the answer was kept");
        }
        std::fs::write(d.join("fail"), "").unwrap();
        assert!(render_inner(&hub, &sch.to_string_lossy(), &ask(301)).await.is_err());
        assert_eq!((touched(), stages()), ((13, 3, 0), 0), "a failed one leaves no staging folder");
        std::fs::remove_file(d.join("fail")).unwrap();
        // given up on while KiCad draws
        std::fs::write(d.join("hang"), "").unwrap();
        let (h, p) = (hub.clone(), pcb.to_string_lossy().into_owned());
        let call = tokio::spawn(async move { render_inner(&h, &p, &json!({"width": 302})).await.map(|_| ()) });
        for _ in 0..200 { if d.join("up").exists() { break } tokio::time::sleep(Duration::from_millis(20)).await }
        assert!(d.join("up").exists() && stages() == 1);
        call.abort();
        assert!(call.await.unwrap_err().is_cancelled());
        assert_eq!((stages(), parts()), (0, 0));
    }

    /// The pictures of one call share KiCad's export of the sheet; an edit between two of them, in the sheet or in one below it, is
    /// exported again and drawn. The stand-in kicad-cli counts its runs and draws the sheet as one bar, as wide as the file says.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_pictures_of_a_call_share_one_export_until_a_sheet_changes() {
        let tmp = crate::plat::tmp::dir("sheetonce");
        let d = tmp.path();
        let cli = d.join("kicad-cli");
        crate::plat::tmp::exe(&cli, r##"#!/bin/sh
D=$(dirname "$0"); echo run >> "$D/log"
[ -e "$D/fail" ] && exit 3
while [ $# -gt 1 ]; do case $1 in -o) out=$2;; esac; shift; done
W=$(sed -n 's/.*bar \([0-9]*\).*/\1/p' "$D/sub.kicad_sch")
printf '<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="100mm" viewBox="0 0 100 100"><rect x="0" y="0" width="%s" height="100" fill="#000000"/></svg>' "$W" > "$out/t.svg"
"##);
        let (root, sub) = (d.join("t.kicad_sch"), d.join("sub.kicad_sch"));
        std::fs::write(&root, "(kicad_sch (sheet (property \"Sheetname\" \"S\") (property \"Sheetfile\" \"sub.kicad_sch\")))").unwrap();
        std::fs::write(&sub, "(kicad_sch (text \"bar 20\"))").unwrap();
        let cli = cli.to_string_lossy().into_owned();
        let once = SheetExport::default();
        let draw = |n: &'static str, x: f64, share: bool| {
            let (cli, root, once, out) = (&cli, &root, &once, d.join(n));
            async move {
                let params = Params::parse(&root.to_string_lossy(), &json!({"kind": "schematic", "margin_mm": 0, "width": 50, "focus": {"x_mm": x, "y_mm": 0, "w_mm": 50, "h_mm": 50}})).unwrap();
                std::fs::create_dir_all(&out).unwrap();
                let hash = content_hash_for(root, Kind::Schematic).unwrap();
                let stage = StageDir::new(d).unwrap();
                let m = render_schematic(cli, root, &params, &out, &stage.0, share.then_some((once, hash.as_str()))).await?;
                Ok::<_, String>(std::fs::read(m["paths"][0].as_str().unwrap()).unwrap())
            }
        };
        let runs = || std::fs::read_to_string(d.join("log")).unwrap_or_default().lines().count();
        // an export that failed is not kept
        std::fs::write(d.join("fail"), "").unwrap();
        assert!(draw("f", 0.0, true).await.is_err());
        std::fs::remove_file(d.join("fail")).unwrap();
        std::fs::remove_file(d.join("log")).unwrap();
        let (a, b) = (draw("a", 0.0, true).await.unwrap(), draw("b", 10.0, true).await.unwrap());
        assert_eq!(runs(), 1, "one export for both");
        assert_ne!(a, b);
        // the same pictures as with an export each
        assert_eq!((draw("c", 0.0, false).await.unwrap(), draw("d", 10.0, false).await.unwrap()), (a.clone(), b));
        assert_eq!(runs(), 3);
        // the sheet below changes: the next picture shows it
        std::fs::write(&sub, "(kicad_sch (text \"bar 40\"))").unwrap();
        let after = draw("e", 0.0, true).await.unwrap();
        assert_eq!(runs(), 4);
        assert_ne!(after, a);
        assert_eq!(after, draw("g", 0.0, false).await.unwrap());
        // nothing is left behind
        drop(once);
        assert!(!std::fs::read_dir(d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".tmp-")));
    }

    /// The pictures of a `render` op: drawn side by side where cores and memory allow (each of the first three waits for the other two),
    /// answered in the order asked, a failure in its own place and no other's; one at a time with two cores, or with little or unknown memory.
    #[tokio::test]
    async fn a_calls_pictures_are_drawn_together_and_answered_in_order() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let seats = Seats(std::sync::Mutex::new((0, 0)));
        let draw = |i: usize| {
            let (now, most) = (&now, &most);
            async move {
                most.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(if i == 0 { 60 } else { 20 })).await;
                now.fetch_sub(1, SeqCst);
                if i == 2 { Err(format!("{i} broke")) } else { Ok(i) }
            }
        };
        let want: Vec<Result<usize, String>> = (0..7).map(|i| if i == 2 { Err("2 broke".into()) } else { Ok(i) }).collect();
        for (cores, free, together) in [(32, Some(1 << 20), 4), (4, Some(1 << 20), 3), (2, Some(1 << 20), 1), (1, Some(1 << 20), 1), (32, Some(2100), 1), (32, None, 1)] {
            most.store(0, SeqCst);
            assert_eq!(in_order(7, 100, &seats, || (cores, free), draw).await, want, "{cores} cores, {free:?} MB");
            assert_eq!(most.load(SeqCst), together, "{cores} cores, {free:?} MB");
            assert_eq!(*seats.0.lock().unwrap(), (0, 0));
        }
        assert!(in_order(0, 100, &seats, || (32, Some(1 << 20)), draw).await.is_empty());
        assert_eq!([1, 2, 3, 4, 5, 64].map(drawings_at_once), [2, 2, 2, 3, 4, 4]);
    }

    #[test]
    fn a_picture_is_refused_only_when_the_computer_could_never_hold_it() {
        let need = view_mb(21_700_000); assert!((2500..3000).contains(&need), "{need}");
        assert_eq!(never_fits(need, None), None, "not known: tried"); assert_eq!(never_fits(need, Some(need)), None);
        let why = never_fits(need, Some(2048)).unwrap();
        assert!(why.contains("takes about 2.7 GB and this computer has 2.0 GB in all"), "{why}");
    }

    /// Killed by the signal, itself or below a shell that passes it on: said as such, with what it needs; another failure keeps its own words.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_killed_kicad_cli_is_said_to_be_killed() {
        let tmp = crate::plat::tmp::dir("killed"); let cli = tmp.path().join("kicad-cli");
        for (body, killed) in [("echo Loading... >&2; kill -9 $$", true), ("echo Loading... >&2; sh -c 'kill -9 $$'; exit $?", true), ("echo Loading... >&2; exit 3", false)] {
            crate::plat::tmp::exe(&cli, &format!("#!/bin/sh\n{body}\n"));
            let e = run_kicad_cli(&cli.to_string_lossy(), &[], None).await.unwrap_err();
            if killed { assert!((e.starts_with(KILLED) || e == KILLED_FOR_MEMORY) && e.contains("memory"), "{e}") } else { assert_eq!(e, "kicad-cli exited with 3: Loading...") }
        }
    }

    /// Its seats are its own: another test that draws real views at the same time would take some of the hub's `VIEW_SEATS`. The stand-in kicad-cli writes `+ view pid` when it starts
    /// and `- view` when its picture is written.
    #[cfg(unix)]
    #[tokio::test]
    async fn board_views_are_drawn_side_by_side_kept_one_by_one_and_stopped_with_the_call() {
        let tmp = crate::plat::tmp::dir("views");
        let d = tmp.path();
        let cli = d.join("kicad-cli");
        crate::plat::tmp::exe(&cli, r#"#!/bin/sh
D=$(dirname "$0"); v=
while [ $# -gt 1 ]; do case $1 in --side) [ -n "$v" ] || v=$2;; --perspective) v=iso;; -o) out=$2;; esac; shift; done
echo "+ $v $$" >> "$D/log"
[ -e "$D/hang" ] && exec sleep 300
if [ -e "$D/meet" ]; then i=0; while [ "$(grep -c '^+' "$D/log")" -lt 3 ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i+1)); done; fi
if [ -e "$D/fail-$v" ]; then echo "$v broke" >&2; exit 3; fi
if [ -e "$D/once-$v" ]; then rm "$D/once-$v"; echo "killed" >&2; exit 3; fi
{ cat "$D/head.png"; printf %s "$v"; } > "$out"
echo "- $v" >> "$D/log"
"#);
        std::fs::write(d.join("head.png"), b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x04\xb0\0\0\x03\x84").unwrap();
        let board = d.join("b.kicad_pcb");
        std::fs::write(&board, "(kicad_pcb)").unwrap();

        static SEATS: Seats = Seats(std::sync::Mutex::new((0, 0)));
        const PLENTY: (usize, Option<u64>) = (32, Some(1 << 20));
        let (cli, board) = (cli.to_string_lossy().into_owned(), board);
        // `cache`: a fresh one draws everything again
        let draw = |cache: &'static str, views: &'static [&'static str], room: (usize, Option<u64>)| {
            let (cli, board, root) = (cli.clone(), board.clone(), d.join(cache));
            async move {
                let params = Params::parse(&board.to_string_lossy(), &json!({"kind": "3d", "views": views})).unwrap();
                let out = root.join(views.join(","));
                std::fs::create_dir_all(&out).unwrap();
                render_pcb_3d(&cli, &board, &params, &out, &|v: &str| root.join(v), &SEATS, &move || room).await
            }
        };
        let log = || std::fs::read_to_string(d.join("log")).unwrap_or_default();
        let fresh_log = || { let _ = std::fs::remove_file(d.join("log")); };
        // the log without the pids: "+top -top +bottom ..."
        let steps = || log().lines().map(|l| l.split(' ').take(2).collect::<String>()).collect::<Vec<_>>().join(" ");
        const THREE: &[&str] = &["top", "bottom", "iso"];
        const ONE_BY_ONE: &str = "+top -top +bottom -bottom +iso -iso";

        // three at once (each waits until all three have started), answered in the order asked for
        std::fs::write(d.join("meet"), "").unwrap();
        let v = draw("a", THREE, PLENTY).await.unwrap();
        assert!(log().lines().take(3).all(|l| l.starts_with('+')), "drawn one after another: {}", steps());
        let names: Vec<_> = v["paths"].as_array().unwrap().iter().map(|p| Path::new(p.as_str().unwrap()).strip_prefix(d).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a/top,bottom,iso/b.3d.top.png", "a/top,bottom,iso/b.3d.bottom.png", "a/top,bottom,iso/b.3d.iso.png"]);
        for (n, view) in names.iter().zip(THREE) {
            assert!(std::fs::read(d.join(n)).unwrap().ends_with(view.as_bytes()), "{n}");
        }
        assert_eq!((&v["width"], &v["height"], &v["views"], &v["cached"]), (&json!(1200), &json!(900), &json!(THREE), &json!(false)));
        assert_eq!(std::fs::read_dir(d.join("a/top,bottom,iso")).unwrap().count(), 3, "no part file left");
        std::fs::remove_file(d.join("meet")).unwrap();

        // a kept view is not drawn again, alone or in another list
        fresh_log();
        assert_eq!(draw("a", &["top"], PLENTY).await.unwrap()["cached"], json!(true));
        assert_eq!(steps(), "");
        assert_eq!(draw("a", &["iso", "front"], PLENTY).await.unwrap()["cached"], json!(false));
        assert_eq!(steps(), "+front -front");

        // short of memory, of cores, or not known: one after another, in order
        for (cache, room) in [("c0", (32, Some(1000))), ("c1", (2, Some(1 << 20))), ("c2", (32, None))] {
            fresh_log();
            draw(cache, THREE, room).await.unwrap();
            assert_eq!(steps(), ONE_BY_ONE, "{room:?}");
        }

        // a view that cannot be drawn: the first one's words, as one by one, though a later one fails too
        for f in ["fail-bottom", "fail-iso"] { std::fs::write(d.join(f), "").unwrap(); }
        for (cache, room) in [("e0", (1, None)), ("e1", PLENTY)] {
            assert_eq!(draw(cache, THREE, room).await.unwrap_err(), "kicad-cli exited with 3: bottom broke", "{room:?}");
        }
        for f in ["fail-bottom", "fail-iso"] { std::fs::remove_file(d.join(f)).unwrap(); }
        // one that failed only beside the others (killed for memory) is drawn again alone
        std::fs::write(d.join("once-bottom"), "").unwrap();
        draw("f", THREE, PLENTY).await.unwrap();
        assert!(!d.join("once-bottom").exists());

        // a dropped call stops every view it started and leaves no file
        std::fs::write(d.join("hang"), "").unwrap();
        fresh_log();
        let started = async { while log().lines().count() < 3 { tokio::time::sleep(Duration::from_millis(20)).await } };
        tokio::select! {
            r = draw("g", THREE, PLENTY) => panic!("{r:?}"),
            r = tokio::time::timeout(Duration::from_secs(30), started) => r.expect("three views start"),
        }
        let pids: Vec<i32> = log().lines().map(|l| l.rsplit(' ').next().unwrap().parse().unwrap()).collect();
        assert_eq!(pids.len(), 3);
        for pid in pids {
            for i in 0.. {
                if unsafe { libc::kill(pid, 0) } != 0 { break }
                assert!(i < 500, "view {pid} still runs");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        assert_eq!(*SEATS.0.lock().unwrap(), (0, 0));
    }
}
