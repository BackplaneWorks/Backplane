//! P1-6 (pre-commit op-batch validation, `delete {optional: true}`, resumable split report)
//! and P3-1 (`place_footprint` commit-boundary helpers) for `kicad_edit`.
use super::*;

/// Whether a `kicad_edit` selector kind is valid for a board or schematic document.
pub(super) fn valid_kind_for(kind: &str, board: bool) -> Result<(), String> {
    if board && matches!(kind, "net" | "pad") {
        return Ok(());
    }
    if kind == "text" {
        return Ok(());
    }
    let (_, is_board) = kind_types(kind).ok_or_else(|| format!("unknown kind `{kind}` ({KINDS})"))?;
    if is_board != board {
        return Err(format!(
            "`{kind}` is a {} kind; this document is the {}",
            if is_board { "board" } else { "schematic" },
            if board { "board" } else { "schematic" }
        ));
    }
    Ok(())
}

/// All verbs recognized by `kicad_edit` (including peer-wired ops when present in `kedit.rs`).
const KNOWN_VERBS: &[&str] = &[
    "find",
    "move",
    "set",
    "flip",
    "add",
    "delete",
    "ipc",
    "netclass",
    "rule",
    "refill",
    "route",
    "place",
    "place_footprint",
    "check",
    "reload_library",
    "import_netlist",
    "page_settings",
    "title_block",
    "revert",
    "close",
    "corridor",
    "lib_inspect",
    "lib_search",
    "library",
    "replicate",
];

/// Non-filter metadata keys that `matches()` ignores; they never satisfy `delete`'s filter guard.
fn is_non_filter_selector_key(k: &str) -> bool {
    matches!(k, "kind" | "fields" | "raw" | "limit" | "optional")
}

/// Parsed target of a `delete` op.
#[derive(Clone, Debug, PartialEq)]
pub enum DeleteTarget {
    /// Selector object (normalized with `kind`, with `"optional"` stripped).
    Selector(Value),
    /// Explicit item UUID strings.
    Ids(Vec<String>),
}

/// Validated `delete` op specification.
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteSpec {
    pub target: DeleteTarget,
    pub optional: bool,
}

/// Parse and validate a `delete` op, enforcing the safety guard (`delete needs more than a kind`)
/// using only real filter keys (ignoring `kind`, `fields`, `raw`, `limit`, `optional`).
pub fn parse_delete(op: &Value, board: bool) -> Result<DeleteSpec, String> {
    let t = &op["delete"];
    let top_opt = match op.get("optional") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("delete.optional must be boolean".into()),
    };
    let inner_opt = match t.as_object().and_then(|o| o.get("optional")) {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("delete.optional must be boolean".into()),
    };
    if let (Some(a), Some(b)) = (top_opt, inner_opt) {
        if a != b {
            return Err("delete.optional disagrees between op and selector".into());
        }
    }
    let optional = top_opt.or(inner_opt).unwrap_or(false);

    if t.is_object() {
        let mut sel = selector(t, board);
        if let Some(o) = sel.as_object_mut() {
            o.remove("optional");
        }
        let kind = sel["kind"].as_str().unwrap_or("");
        if kind.is_empty() {
            return Err("delete selector needs a kind".into());
        }
        valid_kind_for(kind, board)?;
        let real_filters = sel
            .as_object()
            .map(|o| {
                o.keys()
                    .filter(|k| !is_non_filter_selector_key(k.as_str()))
                    .count()
            })
            .unwrap_or(0);
        if real_filters == 0 {
            return Err("delete needs more than a kind: say which (id, ref, net, near, ...)".into());
        }
        if let Some(near) = sel.get("near") {
            validate_near(near)?;
        }
        Ok(DeleteSpec {
            target: DeleteTarget::Selector(sel),
            optional,
        })
    } else if let Some(arr) = t.as_array() {
        let mut ids = Vec::with_capacity(arr.len());
        for item in arr {
            let s = item
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or("delete id list entries must be non-empty UUID strings")?;
            ids.push(s.to_string());
        }
        Ok(DeleteSpec {
            target: DeleteTarget::Ids(ids),
            optional,
        })
    } else if let Some(s) = t.as_str() {
        if s.trim().is_empty() {
            return Err("delete id must be a non-empty UUID string or selector object".into());
        }
        Ok(DeleteSpec {
            target: DeleteTarget::Ids(vec![s.to_string()]),
            optional,
        })
    } else {
        Err("delete takes a selector object, an item UUID, or a list of UUIDs".into())
    }
}

/// Evaluate a KiCad `DeleteItems` response.
/// When `optional` is true, `IDS_NONEXISTENT` entries are skipped instead of failing the batch
/// and only actually deleted/deferred items are counted.
pub fn check_delete_response(
    r: &Value,
    fallback_count: usize,
    optional: bool,
) -> Result<usize, String> {
    let Some(items) = r["deleted_items"].as_array() else {
        return Ok(fallback_count);
    };
    if items.is_empty() {
        return Ok(fallback_count);
    }
    let mut deleted = 0usize;
    for d in items {
        let status = d["status"].as_str().unwrap_or("IDS_OK");
        match status {
            "IDS_OK" | "IDS_DEFERRED" | "" => deleted += 1,
            "IDS_NONEXISTENT" if optional => {}
            other => {
                return Err(format!(
                    "{other} {}",
                    d["id"]["value"].as_str().unwrap_or("")
                ))
            }
        }
    }
    Ok(deleted)
}

fn validate_near(v: &Value) -> Result<(), String> {
    if pair(v).is_none() {
        return Err("near is [x, y] or [x, y, radius] in mm".into());
    }
    if let Some(arr) = v.as_array() {
        if arr.len() > 3 {
            return Err("near is [x, y] or [x, y, radius] in mm".into());
        }
        if let Some(r) = arr.get(2) {
            if !r.as_f64().is_some_and(|x| x.is_finite() && x >= 0.0) {
                return Err("near radius must be a non-negative number in mm".into());
            }
        }
    }
    Ok(())
}

fn is_pos_num(v: &Value) -> bool {
    v.as_f64().is_some_and(|n| n.is_finite() && n > 0.0)
}

fn is_nonneg_num(v: &Value) -> bool {
    v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0)
}

fn is_pos_num_or_pair(v: &Value) -> bool {
    is_pos_num(v)
        || pair(v).is_some_and(|(w, h)| w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
}

fn is_nonneg_num_or_pair(v: &Value) -> bool {
    is_nonneg_num(v)
        || pair(v).is_some_and(|(w, h)| w.is_finite() && h.is_finite() && w >= 0.0 && h >= 0.0)
}

fn is_pin_ref(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| s.split_once('.').is_some_and(|(r, p)| !r.is_empty() && !p.is_empty()))
}

fn validate_sch_point(v: &Value, label: &str) -> Result<(), String> {
    if is_pin_ref(v) {
        return Ok(());
    }
    point(v, label).map(|_| ())
}

fn is_pad_ref_str(s: &str) -> bool {
    s.split_once('.')
        .is_some_and(|(r, p)| !r.is_empty() && !p.is_empty())
}

fn is_pad_target(target: &Value, board: bool) -> bool {
    if !board {
        return false;
    }
    match target {
        Value::String(s) => is_pad_ref_str(s),
        Value::Array(a) => !a.is_empty() && a.iter().all(|x| x.as_str().is_some_and(is_pad_ref_str)),
        Value::Object(o) => {
            o.get("kind").and_then(Value::as_str) == Some("pad")
                || (o.get("kind").is_none() && o.get("pad").is_some())
        }
        _ => false,
    }
}

fn is_field_target(op: &Value, verb_key: &str) -> bool {
    op.get("field").is_some()
        || op[verb_key]
            .as_object()
            .is_some_and(|o| o.get("field").is_some())
}

// Temporary local check until rebased onto `zombie-graphics`, where this delegates directly
// to `build_for(it, board).map(|_| ())`.
fn validate_shape_or_text_add(kind: &str, v: &Value, board: bool) -> Result<(), String> {
    let Some(o) = v.as_object() else {
        return Err(format!("{kind} needs an object"));
    };
    if kind == "text" {
        if !o.get("text").is_some_and(Value::is_string) {
            return Err("text needs text".into());
        }
        point(o.get("at").ok_or("text needs at")?, "at")?;
        if let Some(rot) = o.get("rot") {
            if !rot.as_f64().is_some_and(f64::is_finite) {
                return Err("text.rot is degrees".into());
            }
        }
        if let Some(sz) = o.get("size") {
            if !is_pos_num_or_pair(sz) {
                return Err("text.size is positive mm or [w, h]".into());
            }
        }
        if let Some(j) = o.get("justify") {
            if !matches!(j.as_str(), Some("left" | "center" | "right")) {
                return Err("justify is left, center or right".into());
            }
        }
        if let Some(l) = o.get("layer") {
            if !board {
                return Err("schematic text has no layer".into());
            }
            if !l.as_str().is_some_and(|s| !s.is_empty()) {
                return Err("layer must be text".into());
            }
        }
        return Ok(());
    }
    if !board {
        return Err("shape requires a board".into());
    }
    let ty = o
        .get("shape_type")
        .or_else(|| o.get("type"))
        .and_then(Value::as_str)
        .ok_or("shape needs shape_type")?;
    if !o.get("layer").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
        return Err("shape needs layer".into());
    }
    match ty {
        "segment" => {
            point(o.get("from").ok_or("segment needs from")?, "from")?;
            point(o.get("to").ok_or("segment needs to")?, "to")?;
        }
        "rect" => {
            let (x, y) = pair(o.get("from").ok_or("rect needs from")?).ok_or("from is [x, y] in mm")?;
            let (u, v2) = pair(o.get("to").ok_or("rect needs to")?).ok_or("to is [x, y] in mm")?;
            if (u - x).abs().min((v2 - y).abs()) == 0.0 {
                return Err("rectangle needs two dimensions".into());
            }
        }
        "rounded_rect" | "slot" => {
            let (x, y) = pair(o.get("from").ok_or("rounded_rect needs from")?).ok_or("from is [x, y] in mm")?;
            let (u, v2) = pair(o.get("to").ok_or("rounded_rect needs to")?).ok_or("to is [x, y] in mm")?;
            let rad = o.get("radius").and_then(Value::as_f64).filter(|n| *n > 0.0).ok_or("radius is positive mm")?;
            let span = (u - x).abs().min((v2 - y).abs());
            if span == 0.0 || 2.0 * rad > span + 1e-9 {
                return Err("rectangle needs two dimensions and radius at most half the shorter side".into());
            }
        }
        "circle" => {
            point(o.get("center").ok_or("circle needs center")?, "center")?;
            if !o.get("radius").is_some_and(is_pos_num) {
                return Err("circle needs positive radius".into());
            }
        }
        "arc" => {
            point(o.get("from").ok_or("arc needs from")?, "from")?;
            point(o.get("mid").ok_or("arc needs mid")?, "mid")?;
            point(o.get("to").ok_or("arc needs to")?, "to")?;
        }
        "poly" => {
            let pts = o.get("points").and_then(Value::as_array).ok_or("poly needs points")?;
            let mut parsed: Vec<(f64, f64)> = pts
                .iter()
                .map(|p| pair(p).ok_or_else(|| "poly points are [x, y] in mm".to_string()))
                .collect::<Result<_, _>>()?;
            if parsed.first() == parsed.last() && parsed.len() > 1 {
                parsed.pop();
            }
            if parsed.len() < 3 || parsed.windows(2).any(|w| w[0] == w[1]) {
                return Err("poly needs distinct corners".into());
            }
        }
        _ => return Err("shape_type is segment, rect, rounded_rect, slot, circle, arc or poly".into()),
    }
    if let Some(w) = o.get("width") {
        if !is_nonneg_num(w) {
            return Err("width is nonnegative mm".into());
        }
    }
    if let Some(f) = o.get("fill") {
        if !f.is_boolean() {
            return Err("fill is boolean".into());
        }
    }
    Ok(())
}

fn validate_add_entry(
    it: &Value,
    board: bool,
    dir: &str,
    seen_sheet_files: &mut Vec<String>,
) -> Result<(), String> {
    if it["@type"].is_string() {
        if it["@type"].as_str().unwrap_or("").is_empty() {
            return Err("raw item @type cannot be empty".into());
        }
        return Ok(());
    }
    if it["sheet"].is_object() {
        if board {
            return Err("a sheet is added to a schematic, not a board".into());
        }
        let v = &it["sheet"];
        if let Some(bad) = v
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.as_str())
            .find(|k| !SHEET_KEYS.contains(k))
        {
            return Err(format!("a new sheet has no `{bad}`: {}", SHEET_KEYS.join(", ")));
        }
        build_sheet(v)?;
        let (file, full) = sheet_file(dir, v["file"].as_str().unwrap_or(""))?;
        if seen_sheet_files.contains(&full) {
            return Err(format!(
                "two new sheets name the file {file}: each new sheet has a file of its own"
            ));
        }
        seen_sheet_files.push(full);
        super::super::knew::paper(v)?;
        super::super::knew::title(v)?;
        return Ok(());
    }
    let Some((k, v)) = it
        .as_object()
        .and_then(|o| o.iter().find(|(k, _)| k.as_str() != "sheet"))
    else {
        return Err("an item to add is {track|via|zone|shape|text|wire|label|junction|no_connect|symbol|sheet: ...} or KiCad's own item with @type".into());
    };
    match k.as_str() {
        "zone" => {
            if !board {
                return Err("zones require a PCB".into());
            }
            build(it)?;
        }
        "track" | "via" => {
            if !board {
                return Err(format!("`{k}` requires a board (.kicad_pcb)"));
            }
            build(it)?;
        }
        "shape" | "text" => validate_shape_or_text_add(k, v, board)?,
        "wire" => {
            if board {
                return Err("`wire` is for a schematic (.kicad_sch); use `track` on a board".into());
            }
            let pts = v.as_array().ok_or("wire is [[x, y], [x, y], ...]")?;
            if pts.len() < 2 {
                return Err("a wire has two points or more".into());
            }
            for p in pts {
                validate_sch_point(p, "a wire point")?;
            }
        }
        "label" => {
            if board {
                return Err("`label` is for a schematic (.kicad_sch)".into());
            }
            if !v.is_object() {
                return Err("label is {text, at, type?, dir?}".into());
            }
            validate_sch_point(&v["at"], "at")?;
            if let Some(d) = v["dir"].as_str() {
                if !matches!(d, "left" | "right" | "up" | "top" | "down" | "bottom") {
                    return Err(format!("label.dir is left, right, up or down, not `{d}`"));
                }
            } else if !v["dir"].is_null() {
                return Err("label.dir is left, right, up or down".into());
            }
        }
        "junction" | "no_connect" => {
            if board {
                return Err(format!("`{k}` is for a schematic (.kicad_sch)"));
            }
            validate_sch_point(v, k)?;
        }
        "symbol" => {
            if board {
                return Err("`symbol` is for a schematic (.kicad_sch); use `place_footprint` on a board".into());
            }
            if !v.is_object() {
                return Err("symbol is {lib: \"Library:Symbol\", at: [x, y], ref?, value?, footprint?, rot?, unit?, fields?, pins?}".into());
            }
            let lib = v["lib"].as_str().unwrap_or("");
            let Some((nick, entry)) = lib.split_once(':') else {
                return Err("symbol.lib is Library:Symbol".into());
            };
            if nick.is_empty() || entry.is_empty() {
                return Err("symbol.lib is Library:Symbol".into());
            }
            validate_sch_point(&v["at"], "at")?;
            if let Some(pins) = v.get("pins") {
                let Some(po) = pins.as_object() else {
                    return Err("pins is {pin: net name}".into());
                };
                if po.values().any(|x| !x.is_string()) {
                    return Err("pins is {pin: net name}".into());
                }
            }
            if let Some(fs) = v.get("fields") {
                let Some(fo) = fs.as_object() else {
                    return Err("fields is {name: text}".into());
                };
                if fo.values().any(|x| !x.is_string()) {
                    return Err("a field's value is text".into());
                }
            }
        }
        other => {
            return Err(format!(
                "cannot add `{other}`: track, via, zone, shape, text, wire, label, junction, no_connect, symbol, sheet, or KiCad's own item with @type"
            ));
        }
    }
    Ok(())
}

/// Strict per-kind validation of every key and value type on `set`/`move` so typos or invalid
/// dimensions fail before any commit rather than causing partial commits.
fn validate_set_key(kind: &str, field_mode: bool, board: bool, k: &str, val: &Value) -> Result<(), String> {
    if k == "raw" {
        return Ok(());
    }
    if field_mode {
        return match k {
            "field" => {
                if val.as_str().is_some_and(|s| !s.is_empty()) {
                    Ok(())
                } else {
                    Err("field must be a non-empty field name".into())
                }
            }
            "at" => point(val, "at").map(|_| ()),
            "rot" | "angle" => {
                if val.as_f64().is_some_and(f64::is_finite) {
                    Ok(())
                } else {
                    Err(format!("{k} is a number (degrees)"))
                }
            }
            "visible" => {
                if val.is_boolean() {
                    Ok(())
                } else {
                    Err("visible must be boolean".into())
                }
            }
            "justify" => {
                let ok = val.as_str().is_some_and(|s| !s.is_empty())
                    || val
                        .as_array()
                        .is_some_and(|a| !a.is_empty() && a.len() <= 2 && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())));
                if ok {
                    Ok(())
                } else {
                    Err("justify is alignment text (e.g. left, center, right)".into())
                }
            }
            "text" | "value" => {
                if val.is_string() {
                    Ok(())
                } else {
                    Err(format!("{k} is text"))
                }
            }
            "size" => {
                if is_pos_num_or_pair(val) {
                    Ok(())
                } else {
                    Err("size is positive mm or [w, h]".into())
                }
            }
            _ => Err(format!("field placement has no settable `{k}` (use at, rot, visible, justify, text, size, or raw)")),
        };
    }

    match (kind, k) {
        // P1-3 pad set
        ("pad", "size") => {
            if is_pos_num_or_pair(val) { Ok(()) } else { Err("pad.size is positive mm or [w, h] in mm".into()) }
        }
        ("pad", "shape") => {
            if val.as_str().is_some_and(|s| !s.is_empty()) { Ok(()) } else { Err("pad.shape is text".into()) }
        }
        ("pad", "roundrect_ratio" | "corner_rounding_ratio" | "chamfer_ratio" | "mask_margin" | "solder_mask_margin" | "paste_margin" | "solder_paste_margin" | "paste_margin_ratio" | "rot" | "angle") => {
            if val.as_f64().is_some_and(f64::is_finite) { Ok(()) } else { Err(format!("pad.{k} must be a number")) }
        }
        ("pad", "clearance") => {
            if is_nonneg_num(val) { Ok(()) } else { Err("pad.clearance is nonnegative mm".into()) }
        }
        ("pad", "drill") => {
            if is_nonneg_num_or_pair(val) { Ok(()) } else { Err("pad.drill is nonnegative mm or [w, h]".into()) }
        }
        ("pad", "teardrop") => {
            if val.is_boolean() || val.is_object() { Ok(()) } else { Err("pad.teardrop is boolean or settings object".into()) }
        }
        ("pad", "net") => {
            if val.is_string() { Ok(()) } else { Err("pad.net is text".into()) }
        }
        ("pad", "at") => point(val, "at").map(|_| ()),
        ("pad", "locked") => {
            if val.is_boolean() { Ok(()) } else { Err("pad.locked must be boolean".into()) }
        }

        // Footprint
        ("footprint", "ref" | "value") => {
            if val.is_string() { Ok(()) } else { Err(format!("{k} is text")) }
        }
        ("footprint", "at") => point(val, "at").map(|_| ()),
        ("footprint", "rot") => {
            if val.as_f64().is_some_and(f64::is_finite) { Ok(()) } else { Err("rot is a number (degrees)".into()) }
        }
        ("footprint", "locked" | "dnp" | "in_bom" | "in_pos" | "in_sim") => {
            if val.is_boolean() { Ok(()) } else { Err(format!("{k} must be boolean")) }
        }
        ("footprint", "fields") => {
            let Some(fo) = val.as_object() else { return Err("fields is {name: text}".into()) };
            if fo.values().any(|x| !x.is_string()) { return Err("a field's value is text".into()) }
            Ok(())
        }

        // Symbol
        ("symbol", "ref" | "value" | "footprint") => {
            if val.is_string() { Ok(()) } else { Err(format!("{k} is text")) }
        }
        ("symbol", "at") => point(val, "at").map(|_| ()),
        ("symbol", "rot") => {
            if val.as_f64().is_some_and(f64::is_finite) { Ok(()) } else { Err("rot is a number (degrees)".into()) }
        }
        ("symbol", "dnp" | "in_bom" | "on_board" | "in_pos" | "in_sim") => {
            if val.is_boolean() { Ok(()) } else { Err(format!("{k} must be boolean")) }
        }
        ("symbol", "fields") => {
            let Some(fo) = val.as_object() else { return Err("fields is {name: text}".into()) };
            if fo.values().any(|x| !x.is_string()) { return Err("a field's value is text".into()) }
            Ok(())
        }

        // Track / Arc / Wire
        ("track" | "arc" | "wire", "from" | "to") => point(val, k).map(|_| ()),
        ("track" | "arc", "width") => {
            if is_pos_num(val) { Ok(()) } else { Err("width is a positive number in mm".into()) }
        }
        ("track" | "arc", "layer" | "net") => {
            if val.is_string() { Ok(()) } else { Err(format!("{k} is text")) }
        }

        // Via
        ("via", "at") => point(val, "at").map(|_| ()),
        ("via", "size" | "drill") => {
            if is_pos_num(val) { Ok(()) } else { Err(format!("via.{k} is a positive number in mm")) }
        }
        ("via", "net") => {
            if val.is_string() { Ok(()) } else { Err("net is text".into()) }
        }

        // Zone
        ("zone", "name" | "net") => {
            if val.is_string() { Ok(()) } else { Err(format!("{k} is text")) }
        }
        ("zone", "priority") => {
            if val.as_u64().is_some_and(|p| p <= u32::MAX as u64) { Ok(()) } else { Err("zone.priority must be an unsigned integer".into()) }
        }
        ("zone", "clearance" | "min_width" | "min_thickness" | "thermal_gap" | "thermal_bridge_width" | "thermal_spoke_width") => {
            zone_dimension(k, val).map(|_| ())
        }
        ("zone", "pad_connection" | "connection" | "zone_connection") => {
            let s = val.as_str().ok_or_else(|| format!("{k} is text"))?;
            zone_conn_enum(s).map(|_| ())
        }
        ("zone", "layers") => zone_layers(val).map(|_| ()),
        ("zone", "thermal_angle") => Err("KiCad does not apply thermal_angle to zones".into()),

        // Label / Junction / NoConnect
        ("label" | "junction" | "no_connect", "at") => point(val, "at").map(|_| ()),
        ("label", "text") => {
            if val.is_string() { Ok(()) } else { Err("text is text".into()) }
        }

        // Shape (P0-1 / P1-4)
        ("shape", "layer") => {
            if val.as_str().is_some_and(|s| !s.is_empty()) { Ok(()) } else { Err("layer must be text".into()) }
        }
        ("shape", "width" | "radius") => {
            if is_nonneg_num(val) { Ok(()) } else { Err(format!("{k} is nonnegative mm")) }
        }
        ("shape", "fill") => {
            if val.is_boolean() { Ok(()) } else { Err("fill is boolean".into()) }
        }
        ("shape", "from" | "to" | "mid" | "center") => point(val, k).map(|_| ()),
        ("shape", "points") => {
            let pts = val.as_array().ok_or("poly needs points")?;
            let mut parsed: Vec<(f64, f64)> = pts
                .iter()
                .map(|p| pair(p).ok_or_else(|| "poly points are [x, y] in mm".to_string()))
                .collect::<Result<_, _>>()?;
            if parsed.first() == parsed.last() && parsed.len() > 1 {
                parsed.pop();
            }
            if parsed.len() < 3 || parsed.windows(2).any(|w| w[0] == w[1]) {
                return Err("poly needs distinct corners".into());
            }
            Ok(())
        }

        // Text (board + schematic, P0-1 / P1-4)
        ("text", "layer") if board => {
            if val.as_str().is_some_and(|s| !s.is_empty()) { Ok(()) } else { Err("layer must be text".into()) }
        }
        ("text", "text") => {
            if val.is_string() { Ok(()) } else { Err("text must be a string".into()) }
        }
        ("text", "at") => point(val, "at").map(|_| ()),
        ("text", "rot") => {
            if val.as_f64().is_some_and(f64::is_finite) { Ok(()) } else { Err("rot is degrees".into()) }
        }
        ("text", "size") => {
            if is_pos_num_or_pair(val) { Ok(()) } else { Err("size is positive mm or [w, h]".into()) }
        }
        ("text", "justify") => {
            if matches!(val.as_str(), Some("left" | "center" | "right")) {
                Ok(())
            } else {
                Err("justify is left, center or right".into())
            }
        }

        _ => Err(format!(
            "{kind} has no settable `{k}` (its row's keys, or raw: {{...}} merged into KiCad's own item)"
        )),
    }
}

fn validate_set_move_flip(op: &Value, v: &str, board: bool) -> Result<(), String> {
    let target = &op[v];
    if target.is_null() {
        return Err(format!("{v} needs a target reference or selector"));
    }
    let pad_mode = v == "set" && is_pad_target(target, board);
    let field_mode = matches!(v, "set" | "move") && is_field_target(op, v);
    let sel = selector(target, board);
    let kind = if pad_mode {
        "pad"
    } else {
        sel["kind"].as_str().unwrap_or("")
    };

    if v == "flip" {
        if !board || kind != "footprint" {
            return Err("flip applies only to PCB footprints".into());
        }
        if op.as_object().is_some_and(|o| o.len() != 1) {
            return Err("flip or set the side in its own op".into());
        }
        return Ok(());
    }

    if !pad_mode {
        valid_kind_for(kind, board)?;
    }
    if let Some(near) = sel.get("near") {
        validate_near(near)?;
    }

    let side = v == "set"
        && kind == "footprint"
        && !field_mode
        && (op.get("layer").is_some() || op.get("side").is_some());
    if side {
        if !board {
            return Err("flip applies only to PCB footprints".into());
        }
        if op.as_object().is_some_and(|o| o.len() != 2) {
            return Err("flip or set the side in its own op".into());
        }
        let s = op
            .get("side")
            .unwrap_or(&op["layer"])
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            s.as_str(),
            "front" | "top" | "f.cu" | "bl_f_cu" | "back" | "bottom" | "b.cu" | "bl_b_cu"
        ) {
            return Err("footprint side must be front (F.Cu) or back (B.Cu)".into());
        }
        return Ok(());
    }

    let with: Map<String, Value> = op
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| {
                    if v == "move" {
                        !matches!(k.as_str(), "move" | "by" | "to")
                    } else {
                        k.as_str() != "set"
                    }
                })
                .map(|(k, val)| (k.clone(), val.clone()))
                .collect()
        })
        .unwrap_or_default();

    if v == "move" {
        if let Some(by) = op.get("by") {
            if pair(by).is_none() {
                return Err("by is [dx, dy] in mm".into());
            }
            if !field_mode && matches!(kind, "track" | "arc" | "wire" | "zone") {
                return Err(format!("a {kind} moves with set: from/to"));
            }
        }
        if let Some(to) = op.get("to") {
            point(to, "to")?;
        }
        let has_move_key = op.get("by").is_some()
            || op.get("to").is_some()
            || with.keys().any(|k| k != "field");
        if !has_move_key {
            return Err("move takes by: [dx, dy], to: [x, y] and/or rot".into());
        }
        for (k, val) in &with {
            validate_set_key(kind, field_mode, board, k, val)?;
        }
        return Ok(());
    }

    // Inline field placement: `{"set": {"ref": "C5", "field": "Value", "at": ..., ...}}`
    let inline_field_keys: Map<String, Value> = if field_mode {
        target
            .as_object()
            .map(|o| {
                o.iter()
                    .filter(|(k, _)| {
                        !matches!(k.as_str(), "kind" | "ref" | "id" | "sheet" | "near" | "field")
                    })
                    .map(|(k, val)| (k.clone(), val.clone()))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Map::new()
    };

    if with.is_empty() && inline_field_keys.is_empty() {
        return Err("set takes the row keys to change (value, fields, at, rot, name, clearance, ...)".into());
    }
    if field_mode
        && inline_field_keys.is_empty()
        && with.len() == 1
        && with.contains_key("field")
    {
        return Err("set with field needs at least one property to change (at, rot, visible, justify, text, size)".into());
    }

    if kind == "symbol" && with.get("raw").is_some_and(|r| !r["definition"].is_null()) {
        return Err("a symbol's library symbol (raw definition, its library id) is not changed by set: KiCad's update of a placed symbol keeps it. Delete the symbol and add the other one (add {symbol: {lib, ref, at}}), then join its pins again".into());
    }

    if kind == "footprint" && !field_mode && with.contains_key("footprint") {
        let Some(lib) = with["footprint"].as_str() else {
            return Err("footprint is Library:Footprint".into());
        };
        if !lib
            .split_once(':')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
        {
            return Err("footprint is Library:Footprint".into());
        }
        if with.len() > 1 {
            return Err("footprint goes in a set of its own (then set the other keys)".into());
        }
        return Ok(());
    }

    for (k, val) in &with {
        validate_set_key(kind, field_mode, board, k, val)?;
    }
    for (k, val) in &inline_field_keys {
        validate_set_key(kind, true, board, k, val)?;
    }
    Ok(())
}

/// Pure local schema & op-shape validation over the *entire* `ops` array before any KiCad IPC
/// command or mutation is sent.
pub fn validate_ops(ops: &[Value], board: bool, path: &str) -> Result<(), String> {
    if ops.is_empty() {
        return Err(format!("ops is a list of edits: {ALL_OPS}"));
    }
    let dir = std::path::Path::new(path)
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut seen_sheet_files: Vec<String> = vec![];

    for (i, op) in ops.iter().enumerate() {
        let Some(obj) = op.as_object() else {
            return Err(format!("op {}: an op must be an object ({ALL_OPS})", i + 1));
        };
        let v = verb(op);
        if v.is_empty() {
            let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
            return Err(format!(
                "op {}: an op is one of {ALL_OPS} (got keys: {})",
                i + 1,
                keys.join(", ")
            ));
        }
        let verbs_in_op: Vec<&str> = KNOWN_VERBS
            .iter()
            .copied()
            .filter(|k| obj.contains_key(*k))
            .collect();
        if verbs_in_op.len() > 1 {
            return Err(format!(
                "op {} ({v}): multiple op verbs ({}) in one object; split into separate ops",
                i + 1,
                verbs_in_op.join(", ")
            ));
        }

        let res: Result<(), String> = match v {
            "find" => {
                let sel = if let Some(k) = op["find"].as_str() {
                    json!({"kind": k})
                } else if op["find"].is_object() {
                    selector(&op["find"], board)
                } else {
                    return Err(format!(
                        "op {} (find): find takes a kind string or selector object",
                        i + 1
                    ));
                };
                let kind = sel["kind"].as_str().unwrap_or("");
                valid_kind_for(kind, board)?;
                if let Some(near) = sel.get("near") {
                    validate_near(near)?;
                }
                if let Some(lim) = sel.get("limit") {
                    if !lim.is_u64() {
                        return Err(format!("op {} (find): limit must be a non-negative integer", i + 1));
                    }
                }
                Ok(())
            }
            "move" | "set" | "flip" => validate_set_move_flip(op, v, board),
            "add" => {
                let list = match &op["add"] {
                    Value::Array(a) => {
                        if a.is_empty() {
                            return Err(format!("op {} (add): add list cannot be empty", i + 1));
                        }
                        a.as_slice()
                    }
                    o if o.is_object() => std::slice::from_ref(o),
                    _ => {
                        return Err(format!(
                            "op {} (add): add takes an item object or a list of item objects",
                            i + 1
                        ))
                    }
                };
                if let Some(fit) = op.get("fit") {
                    let ok = fit.is_boolean()
                        || fit.is_null()
                        || fit
                            .as_array()
                            .is_some_and(|a| a.len() == 4 && a.iter().all(|n| n.as_f64().is_some_and(f64::is_finite)));
                    if !ok {
                        return Err(format!(
                            "op {} (add): fit is false or [x0, y0, x1, y1] in mm",
                            i + 1
                        ));
                    }
                }
                for it in list {
                    validate_add_entry(it, board, &dir, &mut seen_sheet_files)?;
                }
                Ok(())
            }
            "delete" => parse_delete(op, board).map(|_| ()),
            "route" => {
                if !board {
                    return Err(format!(
                        "op {} (route): route takes a board's net names: \"/LED*\" or [\"/SDA\", \"/SCL\"]",
                        i + 1
                    ));
                }
                let ok_pats = match &op["route"] {
                    Value::String(s) => !s.is_empty(),
                    Value::Array(a) => !a.is_empty() && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())),
                    _ => false,
                };
                if !ok_pats {
                    return Err(format!(
                        "op {} (route): route takes a board's net names: \"/LED*\" or [\"/SDA\", \"/SCL\"]",
                        i + 1
                    ));
                }
                for bkey in ["atomic", "ripup", "vias"] {
                    if let Some(b) = op.get(bkey) {
                        if !b.is_boolean() {
                            return Err(format!("op {} (route): {bkey} must be boolean", i + 1));
                        }
                    }
                }
                if let Some(w) = op.get("width") {
                    if !is_pos_num(w) {
                        return Err(format!("op {} (route): width must be a positive number in mm", i + 1));
                    }
                }
                if let Some(b) = op.get("budget") {
                    if !is_nonneg_num(b) {
                        return Err(format!("op {} (route): budget must be a non-negative number (seconds)", i + 1));
                    }
                }
                if let Some(ls) = op.get("layers") {
                    if !ls
                        .as_array()
                        .is_some_and(|a| a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())))
                    {
                        return Err(format!("op {} (route): layers must be a list of copper layer names", i + 1));
                    }
                }
                if let Some(via) = op.get("via") {
                    let ok = via.as_object().is_some_and(|vo| {
                        vo.get("size").is_some_and(is_pos_num)
                            && vo.get("drill").is_some_and(is_pos_num)
                    });
                    if !ok {
                        return Err(format!("op {} (route): via is {{size, drill}} in mm", i + 1));
                    }
                }
                Ok(())
            }
            "corridor" => {
                if !board {
                    return Err(format!("op {} (corridor): corridor requires a board (.kicad_pcb)", i + 1));
                }
                validate_corridor_op(&op["corridor"])
            }
            "check" => {
                if !board {
                    return Err(format!(
                        "op {} (check): check checks a board's clearances: give a .kicad_pcb",
                        i + 1
                    ));
                }
                let c = &op["check"];
                let tracks = c["tracks"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let vias = c["vias"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                if tracks.is_empty() && vias.is_empty() {
                    return Err(format!(
                        "op {} (check): check takes tracks: [{{a: [x, y], b: [x, y], width, net, layer}}] and/or vias: [{{at: [x, y], size, drill, net}}] in millimetres",
                        i + 1
                    ));
                }
                for (ti, t) in tracks.iter().enumerate() {
                    if pair(&t["a"]).is_none() {
                        return Err(format!("op {} (check): check's track {}: a is [x, y] in mm", i + 1, ti + 1));
                    }
                    if pair(&t["b"]).is_none() {
                        return Err(format!("op {} (check): check's track {}: b is [x, y] in mm", i + 1, ti + 1));
                    }
                    if !t["layer"].as_str().is_some_and(|s| !s.is_empty()) {
                        return Err(format!("op {} (check): check's track {}: layer is required", i + 1, ti + 1));
                    }
                }
                for (vi, v2) in vias.iter().enumerate() {
                    if pair(&v2["at"]).is_none() {
                        return Err(format!("op {} (check): check's via {}: at is [x, y] in mm", i + 1, vi + 1));
                    }
                    if !is_pos_num(&v2["size"]) {
                        return Err(format!(
                            "op {} (check): check's via {}: size is its pad's diameter in mm",
                            i + 1,
                            vi + 1
                        ));
                    }
                }
                Ok(())
            }
            "place" => {
                if !board {
                    return Err(format!(
                        "op {} (place): place takes a board's parts and the pin each goes next to: {{place: {{\"C5\": \"U1.26\"}}, within: 2}}",
                        i + 1
                    ));
                }
                let pairs: Vec<(String, String)> = match &op["place"] {
                    Value::Object(o) => o
                        .iter()
                        .map(|(k, val)| (k.clone(), val.as_str().unwrap_or("").to_string()))
                        .collect(),
                    Value::String(s) => vec![(s.clone(), op["near"].as_str().unwrap_or("").to_string())],
                    _ => vec![],
                };
                if pairs.is_empty() {
                    return Err(format!(
                        "op {} (place): place takes a board's parts and the pin each goes next to: {{place: {{\"C5\": \"U1.26\"}}, within: 2}}",
                        i + 1
                    ));
                }
                for (r, target) in &pairs {
                    if !is_pad_ref_str(target) {
                        return Err(format!(
                            "op {} (place): {r}: the pin it goes next to is REF.PAD, e.g. U1.26",
                            i + 1
                        ));
                    }
                }
                Ok(())
            }
            "place_footprint" => {
                if !board {
                    return Err(format!(
                        "op {} (place_footprint): place_footprint is for a board (.kicad_pcb)",
                        i + 1
                    ));
                }
                prepare_place_footprint_batch(&op["place_footprint"], json!({})).map(|_| ())
            }
            "netclass" => netclass_msgs(&op["netclass"], &json!({})).map(|_| ()),
            "rule" => {
                let list = match &op["rule"] {
                    Value::Array(a) => a.as_slice(),
                    o if o.is_object() => std::slice::from_ref(o),
                    _ => return Err(format!("op {} (rule): rule takes a rule object or list", i + 1)),
                };
                if list.is_empty() {
                    return Err(format!("op {} (rule): rule list cannot be empty", i + 1));
                }
                for r in list {
                    if !r["remove"].is_string() {
                        rule_msg(r)?;
                    }
                }
                Ok(())
            }
            "refill" => match &op["refill"] {
                Value::Bool(true) => Ok(()),
                Value::Array(a) if a.iter().all(Value::is_string) => Ok(()),
                _ => Err("refill takes true or a list of zone UUIDs".into()),
            },
            "reload_library" => reload_library_msg(&op["reload_library"], board).map(|_| ()),
            "import_netlist" => {
                if !board {
                    return Err(format!(
                        "op {} (import_netlist): import_netlist is for a board (.kicad_pcb)",
                        i + 1
                    ));
                }
                import_netlist_spec(&op["import_netlist"], path).map(|_| ())
            }
            "page_settings" => page_settings_msg(&op["page_settings"], &json!({})).map(|_| ()),
            "title_block" => title_block_msg(&op["title_block"], &json!({})).map(|_| ()),
            "revert" => {
                if op["revert"].as_bool() == Some(false) {
                    Err("revert takes true".into())
                } else {
                    Ok(())
                }
            }
            "close" => {
                if op["close"].as_bool() == Some(false) {
                    Err("close takes true".into())
                } else {
                    Ok(())
                }
            }
            "ipc" => {
                if !op["ipc"]["type"].as_str().is_some_and(|s| !s.is_empty()) {
                    Err("ipc is {type, message}".into())
                } else {
                    Ok(())
                }
            }
            "lib_inspect" => match &op["lib_inspect"] {
                Value::String(s) if !s.trim().is_empty() => Ok(()),
                Value::Object(_) => Ok(()),
                _ => Err("lib_inspect takes \"Lib:Name\" or {id?, symbol?, footprint?, ids?, kind?, library?, name?}".into()),
            },
            "lib_search" => match &op["lib_search"] {
                Value::String(_) => Ok(()),
                Value::Object(o) => {
                    if let Some(lim) = o.get("limit") {
                        if !lim.is_u64() {
                            return Err(format!(
                                "op {} (lib_search): limit must be a non-negative integer",
                                i + 1
                            ));
                        }
                    }
                    Ok(())
                }
                _ => Err("lib_search takes a query string or {query?, kind?, library?, scope?, limit?}".into()),
            },
            "library" => {
                let Some(lo) = op["library"].as_object() else {
                    return Err(format!(
                        "op {} (library): library takes {{save, as, ...}} or {{add_table_entry: {{nickname, uri, ...}}}}",
                        i + 1
                    ));
                };
                let has_save = lo.get("save").is_some_and(|s| s.is_string() || s.is_object());
                let has_add = lo
                    .get("add_table_entry")
                    .or_else(|| lo.get("add"))
                    .is_some_and(Value::is_object);
                if !has_save && !has_add {
                    return Err(format!(
                        "op {} (library): library needs `save` or `add_table_entry`/`add`",
                        i + 1
                    ));
                }
                Ok(())
            }
            "replicate" => {
                if !board {
                    return Err(format!("op {} (replicate): replicate is for a board (.kicad_pcb)", i + 1));
                }
                let Some(ro) = op["replicate"].as_object() else {
                    return Err(format!("op {} (replicate): replicate takes {{from, to, copy?}}", i + 1));
                };
                if !ro.get("from").is_some_and(|x| x.as_str().is_some_and(|s| !s.is_empty())) {
                    return Err(format!("op {} (replicate): replicate.from is required", i + 1));
                }
                let ok_to = match ro.get("to") {
                    Some(Value::String(s)) => !s.is_empty(),
                    Some(Value::Array(a)) => !a.is_empty() && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())),
                    _ => false,
                };
                if !ok_to {
                    return Err(format!("op {} (replicate): replicate.to must be a non-empty name or list", i + 1));
                }
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = res {
            return Err(format!("op {} ({v}): {e}", i + 1));
        }
    }
    Ok(())
}

/// Pure local validation for a `corridor` op payload (P2-4).
pub fn validate_corridor_op(v: &Value) -> Result<(), String> {
    let Some(co) = v.as_object() else {
        return Err(
            "corridor is {from: [x, y], to: [x, y], layer, net or nets: [p, n], width?, gap?}"
                .into(),
        );
    };
    let from_pt = pair(co.get("from").ok_or("corridor.from is [x, y] in mm")?)
        .ok_or("corridor.from is [x, y] in mm")?;
    let to_pt = pair(co.get("to").ok_or("corridor.to is [x, y] in mm")?)
        .ok_or("corridor.to is [x, y] in mm")?;
    if (from_pt.0 - to_pt.0).hypot(from_pt.1 - to_pt.1) <= 1e-9 {
        return Err("corridor from and to must be distinct points".into());
    }
    if !co
        .get("layer")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
    {
        return Err("corridor.layer is required".into());
    }
    let has_net = co
        .get("net")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let has_nets = co.get("nets").and_then(Value::as_array).is_some_and(|a| {
        a.len() == 2 && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty()))
    });
    if !has_net && !has_nets {
        return Err("corridor needs net (string) or nets: [pos, neg]".into());
    }
    if let Some(w) = co.get("width") {
        if !is_pos_num(w) {
            return Err("width must be positive mm".into());
        }
    }
    if let Some(g) = co.get("gap") {
        if !is_pos_num(g) {
            return Err("gap must be positive mm".into());
        }
    }
    Ok(())
}

/// Prepared `place_footprint` entry: IPC `PlaceFootprintFromLibrary` message plus optional
/// post-placement `apply("footprint", ...)` keys (`ref`, `value`, `fields`).
#[derive(Clone, Debug)]
pub struct PreparedFootprint {
    pub msg: Value,
    pub lib: String,
    pub post: Map<String, Value>,
}

/// Validate and prepare all entries of a `place_footprint` op before starting any KiCad commit.
/// Returns `(entries, has_post_updates)` so `kedit.rs` knows whether it must commit the staged
/// `PlaceFootprintFromLibrary` additions before sending `UpdateItems` (P3-1).
pub fn prepare_place_footprint_batch(
    v: &Value,
    header: Value,
) -> Result<(Vec<PreparedFootprint>, bool), String> {
    let list = match v {
        Value::Array(a) => a.as_slice(),
        o => std::slice::from_ref(o),
    };
    if list.is_empty() {
        return Err("place_footprint needs at least one footprint entry".into());
    }
    let mut out = Vec::with_capacity(list.len());
    let mut any_post = false;
    for entry in list {
        let (msg, post) = place_footprint_msg(entry, header.clone())?;
        let lib = format!(
            "{}:{}",
            msg["lib_id"]["library_nickname"].as_str().unwrap_or(""),
            msg["lib_id"]["entry_name"].as_str().unwrap_or("")
        );
        if !post.is_empty() {
            any_post = true;
        }
        out.push(PreparedFootprint { msg, lib, post });
    }
    Ok((out, any_post))
}

/// Non-transactional op verbs that apply outside `BeginCommit`/`EndCommit` and are NOT undone by `CMA_DROP`.
pub fn is_nontransactional_verb(v: &str) -> bool {
    matches!(
        v,
        "netclass"
            | "rule"
            | "refill"
            | "reload_library"
            | "import_netlist"
            | "page_settings"
            | "title_block"
            | "revert"
            | "close"
            | "ipc"
            | "library"
            | "replicate"
    )
}

/// Outcome of rolling back committed `place_footprint` items when post-placement `UpdateItems` fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RollbackReport {
    /// KIIDs confirmed removed (`IDS_OK`).
    pub deleted: Vec<String>,
    /// KIIDs whose removal was deferred (`IDS_DEFERRED`) or unconfirmed / failed (may still exist on the board).
    pub retained_or_uncertain: Vec<String>,
    /// Step-level failures during rollback (`CMA_DROP`, `BeginCommit`, `DeleteItems`, `EndCommit`).
    pub errors: Vec<String>,
}

impl RollbackReport {
    pub fn is_clean(&self) -> bool {
        self.retained_or_uncertain.is_empty() && self.errors.is_empty()
    }
}

/// Verify a `DeleteItems` reply during rollback: only `IDS_OK` confirms an item was removed.
/// `IDS_DEFERRED`, missing entries, or any other status leave the KIID in `retained_or_uncertain`.
pub fn check_rollback_delete(r: &Value, expected_ids: &[String]) -> RollbackReport {
    let mut rep = RollbackReport {
        deleted: vec![],
        retained_or_uncertain: vec![],
        errors: vec![],
    };
    let Some(items) = r["deleted_items"].as_array() else {
        rep.retained_or_uncertain = expected_ids.to_vec();
        rep.errors
            .push("DeleteItems returned no deleted_items confirmation".into());
        return rep;
    };
    let mut seen = std::collections::HashSet::new();
    for d in items {
        let id = d["id"]["value"].as_str().unwrap_or("").to_string();
        let status = d["status"].as_str().unwrap_or("");
        if !id.is_empty() {
            seen.insert(id.clone());
        }
        if status == "IDS_OK" {
            if !id.is_empty() {
                rep.deleted.push(id);
            }
        } else {
            if !id.is_empty() {
                rep.retained_or_uncertain.push(id.clone());
            }
            rep.errors.push(format!(
                "rollback delete {} returned {}",
                if id.is_empty() { "<unknown>" } else { &id },
                if status.is_empty() { "<empty status>" } else { status }
            ));
        }
    }
    for exp in expected_ids {
        if !seen.contains(exp) {
            rep.retained_or_uncertain.push(exp.clone());
            rep.errors
                .push(format!("rollback delete omitted confirmation for {exp}"));
        }
    }
    rep
}

/// How an earlier commit split occurred in `Run`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitState {
    #[default]
    None,
    /// Op `s` (1-indexed) called `settle`: changes strictly before op `s` (`1..s`) were committed.
    BeforeOp(usize),
    /// Op `s` (1-indexed) was an `add` that committed new sheets (and everything before op `s`).
    /// `only_sheets` is true only when op `s` contained no non-sheet items (so op `s` itself is
    /// fully committed); when false, op `s`'s non-sheet items remain uncommitted until a later settle.
    SheetsInOp { op: usize, only_sheets: bool },
    /// Op `s` (1-indexed) fully committed itself and everything before it (e.g. `place_footprint`
    /// with post-placement `UpdateItems`).
    ThroughOp(usize),
}

/// Structured resumable report when a `kicad_edit` batch fails after an earlier commit split.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitReport {
    /// 1-indexed count of ops fully committed before the failure (`ops[..committed_through]`).
    pub committed_through: usize,
    /// 1-indexed op number that failed.
    pub failed_op: usize,
    /// Verb of the failing op.
    pub failed_verb: String,
    /// Whether the committed prefix was saved to disk (`Some(true)` saved, `Some(false)` not saved / save failed).
    pub saved: Option<bool>,
    /// Resumable list of ops that were dropped and can be re-sent as `ops` (after fixing the failing op).
    /// Already-applied non-transactional ops before `failed_op` are excluded so replay does not duplicate them.
    pub dropped_ops: Vec<Value>,
    /// 1-indexed original op positions corresponding to each entry in `dropped_ops`.
    pub dropped_op_indices: Vec<usize>,
    /// Non-transactional ops that ran before the failure and were not undone.
    pub already_applied: Vec<String>,
    /// Set to `Some(op_num)` when op `op_num` had its new `{sheet: ...}` items committed, while its
    /// non-sheet items were dropped (and retained in `dropped_ops` with `{sheet: ...}` stripped).
    pub partial_sheets_op: Option<usize>,
    /// True when rollback or commit-end status was ambiguous; callers must inspect the document
    /// instead of blindly replaying `dropped_ops`.
    pub replay_unsafe: bool,
    /// KIIDs that may remain in the document after a failed or deferred rollback.
    pub retained_ids: Vec<String>,
}

/// Error returned by `run_with_timeouts_err`, pairing the human-readable error message with an
/// optional structured [`SplitReport`], retained/uncertain KIIDs (if rollback was incomplete),
/// and partial results from committed ops.
#[derive(Clone, Debug, PartialEq)]
pub struct RunError {
    pub message: String,
    pub split: Option<SplitReport>,
    pub partial_results: Vec<Value>,
    pub retained_ids: Vec<String>,
    pub replay_unsafe: bool,
}

impl RunError {
    pub fn plain(message: String) -> Self {
        Self {
            message,
            split: None,
            partial_results: vec![],
            retained_ids: vec![],
            replay_unsafe: false,
        }
    }

    pub fn ambiguous(message: String, retained_ids: Vec<String>) -> Self {
        Self {
            message,
            split: None,
            partial_results: vec![],
            retained_ids,
            replay_unsafe: true,
        }
    }

    /// Attach structured split/resumable fields onto an MCP tool error JSON object (in addition to `"error"`).
    pub fn attach_to_json(&self, out: &mut Value) {
        let Some(obj) = out.as_object_mut() else {
            return;
        };
        if !self.retained_ids.is_empty() {
            obj.insert("retained_ids".into(), json!(self.retained_ids));
        }
        if self.replay_unsafe {
            obj.insert("replay_unsafe".into(), json!(true));
        }
        if let Some(ref s) = self.split {
            obj.insert("committed_through".into(), json!(s.committed_through));
            obj.insert("failed_op".into(), json!(s.failed_op));
            if let Some(saved) = s.saved {
                obj.insert("committed_saved".into(), json!(saved));
            }
            if !(self.replay_unsafe || s.replay_unsafe) {
                obj.insert("dropped_ops".into(), json!(s.dropped_ops));
                obj.insert("dropped_op_indices".into(), json!(s.dropped_op_indices));
            } else {
                obj.insert("replay_unsafe".into(), json!(true));
            }
            if !s.retained_ids.is_empty() && !obj.contains_key("retained_ids") {
                obj.insert("retained_ids".into(), json!(s.retained_ids));
            }
            if !s.already_applied.is_empty() {
                obj.insert("already_applied".into(), json!(s.already_applied));
            }
            if let Some(op_num) = s.partial_sheets_op {
                obj.insert("partial_sheets_op".into(), json!(op_num));
            }
            if !self.partial_results.is_empty() {
                obj.insert("partial_results".into(), json!(self.partial_results));
            }
        }
    }
}

/// Strip already-committed `{sheet: ...}` items from a mixed `add` op so re-sending it will not
/// try to create those sheets a second time. Returns `None` if the op contained only `{sheet: ...}` items.
fn strip_sheet_items(op: &Value) -> Option<Value> {
    let mut clone = op.clone();
    match clone.get("add") {
        Some(Value::Array(a)) => {
            let rest: Vec<Value> = a
                .iter()
                .filter(|it| !it["sheet"].is_object())
                .cloned()
                .collect();
            if rest.is_empty() {
                None
            } else {
                clone["add"] = Value::Array(rest);
                Some(clone)
            }
        }
        Some(o) if o["sheet"].is_object() => None,
        _ => Some(clone),
    }
}

/// Collect dropped ops starting from 0-indexed `from_idx`, filtering out non-transactional ops
/// at indices `< failed_idx` that already applied and were NOT undone by `CMA_DROP`.
fn collect_dropped_ops(ops: &[Value], from_idx: usize, failed_idx: usize) -> (Vec<Value>, Vec<usize>) {
    let mut dropped_ops = vec![];
    let mut dropped_op_indices = vec![];
    for (k, op) in ops.iter().enumerate().skip(from_idx) {
        if k < failed_idx && is_nontransactional_verb(verb(op)) {
            continue;
        }
        dropped_ops.push(op.clone());
        dropped_op_indices.push(k + 1);
    }
    (dropped_ops, dropped_op_indices)
}

/// Build the structured [`SplitReport`] for a failure at 0-indexed `failed_idx` when `state != SplitState::None`.
pub fn build_split_report(
    ops: &[Value],
    failed_idx: usize,
    state: SplitState,
    saved: Option<bool>,
    already_applied: Vec<String>,
) -> Option<SplitReport> {
    let failed_op = failed_idx + 1;
    let failed_verb = ops.get(failed_idx).map(verb).unwrap_or("").to_string();

    match state {
        SplitState::None => None,
        SplitState::BeforeOp(split_op) => {
            let committed_through = split_op.saturating_sub(1);
            let (dropped_ops, dropped_op_indices) =
                collect_dropped_ops(ops, committed_through, failed_idx);
            Some(SplitReport {
                committed_through,
                failed_op,
                failed_verb,
                saved,
                dropped_ops,
                dropped_op_indices,
                already_applied,
                partial_sheets_op: None,
                replay_unsafe: false,
                retained_ids: vec![],
            })
        }
        SplitState::ThroughOp(split_op) => {
            let committed_through = split_op.min(failed_idx);
            let (dropped_ops, dropped_op_indices) =
                collect_dropped_ops(ops, committed_through, failed_idx);
            Some(SplitReport {
                committed_through,
                failed_op,
                failed_verb,
                saved,
                dropped_ops,
                dropped_op_indices,
                already_applied,
                partial_sheets_op: None,
                replay_unsafe: false,
                retained_ids: vec![],
            })
        }
        SplitState::SheetsInOp { op: split_op, only_sheets } => {
            let split_idx = split_op.saturating_sub(1);
            if failed_idx == split_idx || !only_sheets {
                // Either failed inside `split_op`, or `split_op` also had non-sheet additions that
                // were left in an open commit and dropped when a later op failed with no settle in between!
                let committed_through = split_idx;
                let mut dropped_ops = vec![];
                let mut dropped_op_indices = vec![];
                if let Some(cleaned) = ops.get(split_idx).and_then(strip_sheet_items) {
                    dropped_ops.push(cleaned);
                    dropped_op_indices.push(split_op);
                }
                let (tail_ops, tail_idx) = collect_dropped_ops(ops, split_op, failed_idx);
                dropped_ops.extend(tail_ops);
                dropped_op_indices.extend(tail_idx);
                Some(SplitReport {
                    committed_through,
                    failed_op,
                    failed_verb,
                    saved,
                    dropped_ops,
                    dropped_op_indices,
                    already_applied,
                    partial_sheets_op: Some(split_op),
                    replay_unsafe: false,
                    retained_ids: vec![],
                })
            } else {
                // `split_op` contained ONLY sheets and completed cleanly before a later op failed.
                let committed_through = split_op;
                let (dropped_ops, dropped_op_indices) =
                    collect_dropped_ops(ops, committed_through, failed_idx);
                Some(SplitReport {
                    committed_through,
                    failed_op,
                    failed_verb,
                    saved,
                    dropped_ops,
                    dropped_op_indices,
                    already_applied,
                    partial_sheets_op: None,
                    replay_unsafe: false,
                    retained_ids: vec![],
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_delete_supports_optional_and_keeps_safety_guard() {
        // Safety guard still triggers even when non-filter keys (`optional`, `limit`, `fields`, `raw`) are present!
        for bad in [
            json!({"delete": {"kind": "junction", "optional": true}}),
            json!({"delete": {"kind": "track"}, "optional": true}),
            json!({"delete": {"kind": "shape", "limit": 1}}),
            json!({"delete": {"kind": "shape", "limit": 1, "optional": true}}),
            json!({"delete": {"kind": "track", "fields": true}}),
            json!({"delete": {"kind": "track", "raw": true}}),
            json!({"delete": {"optional": true}}),
        ] {
            let board = bad["delete"]["kind"] != "junction";
            let e = parse_delete(&bad, board).unwrap_err();
            assert!(e.contains("delete needs more than a kind"), "{bad} -> {e}");
        }

        // Valid optional selector strips `optional` from the selector object.
        let spec = parse_delete(
            &json!({"delete": {"kind": "junction", "near": [10.0, 20.0, 5.0], "optional": true}}),
            false,
        )
        .unwrap();
        assert!(spec.optional);
        assert_eq!(
            spec.target,
            DeleteTarget::Selector(json!({"kind": "junction", "near": [10.0, 20.0, 5.0]}))
        );

        // Top-level optional works with selector and with UUIDs.
        let spec2 = parse_delete(&json!({"delete": ["u1", "u2"], "optional": true}), true).unwrap();
        assert!(spec2.optional);
        assert_eq!(
            spec2.target,
            DeleteTarget::Ids(vec!["u1".into(), "u2".into()])
        );

        // Disagreement between top-level and inner optional is rejected.
        assert!(parse_delete(
            &json!({"delete": {"kind": "track", "net": "GND", "optional": true}, "optional": false}),
            true
        )
        .is_err());

        // Non-boolean optional is rejected.
        assert!(parse_delete(
            &json!({"delete": {"kind": "track", "net": "GND"}, "optional": "yes"}),
            true
        )
        .is_err());
    }

    #[test]
    fn check_delete_response_handles_optional_nonexistent() {
        let resp = json!({
            "deleted_items": [
                {"id": {"value": "u1"}, "status": "IDS_OK"},
                {"id": {"value": "u2"}, "status": "IDS_NONEXISTENT"}
            ]
        });
        assert!(check_delete_response(&resp, 2, false).unwrap_err().contains("IDS_NONEXISTENT"));
        assert_eq!(check_delete_response(&resp, 2, true).unwrap(), 1);

        // Non-NONEXISTENT errors still fail even when optional: true.
        let locked = json!({
            "deleted_items": [
                {"id": {"value": "u1"}, "status": "IDS_IMMUTABLE"}
            ]
        });
        assert!(check_delete_response(&locked, 1, true).unwrap_err().contains("IDS_IMMUTABLE"));
    }

    #[test]
    fn validate_ops_catches_late_schema_typos_and_bad_types() {
        // Op 1 is valid, op 2 has empty `set` keys -> caught before anything runs.
        let ops = vec![
            json!({"move": "R1", "by": [1, 0]}),
            json!({"set": "R2"}),
        ];
        let e = validate_ops(&ops, true, "/p/b.kicad_pcb").unwrap_err();
        assert!(e.starts_with("op 2 (set):"), "{e}");

        // Typo key on `set` (e.g. `exclude_from_bom` or `valeu`) caught before commit!
        let e = validate_ops(
            &[
                json!({"move": "R1", "by": [1, 0]}),
                json!({"set": "R2", "exclude_from_bom": true}),
            ],
            false,
            "/p/b.kicad_sch",
        )
        .unwrap_err();
        assert!(e.contains("op 2 (set)") && e.contains("no settable `exclude_from_bom`"), "{e}");

        // Bad dimension types on `set` (non-numeric track width, negative via size) caught!
        let e = validate_ops(
            &[json!({"set": {"kind": "track", "net": "GND"}, "width": "0.2"})],
            true,
            "/p/b.kicad_pcb",
        )
        .unwrap_err();
        assert!(e.contains("op 1 (set)") && e.contains("width"), "{e}");

        let e = validate_ops(
            &[json!({"set": {"kind": "via", "net": "GND"}, "size": -0.5})],
            true,
            "/p/b.kicad_pcb",
        )
        .unwrap_err();
        assert!(e.contains("op 1 (set)") && e.contains("size"), "{e}");

        // Multiple verbs in one op -> caught.
        let e = validate_ops(
            &[json!({"move": "R1", "by": [1, 0], "delete": "u1"})],
            true,
            "/p/b.kicad_pcb",
        )
        .unwrap_err();
        assert!(e.contains("multiple op verbs"), "{e}");

        // Board-only op on schematic -> caught.
        let e = validate_ops(&[json!({"import_netlist": true})], false, "/p/b.kicad_sch").unwrap_err();
        assert!(e.contains("op 1 (import_netlist)") && e.contains("board"), "{e}");

        // `move` with `by` on wire -> caught.
        let e = validate_ops(
            &[json!({"move": {"kind": "wire", "near": [10, 20]}, "by": [1, 0]})],
            false,
            "/p/b.kicad_sch",
        )
        .unwrap_err();
        assert!(e.contains("moves with set: from/to"), "{e}");

        // Malformed `place_footprint` at op 2 -> caught before op 1 runs.
        let ops = vec![
            json!({"import_netlist": true}),
            json!({"place_footprint": {"lib": "NoColon", "at": [1, 2]}}),
        ];
        let e = validate_ops(&ops, true, "/p/b.kicad_pcb").unwrap_err();
        assert!(e.starts_with("op 2 (place_footprint):"), "{e}");
    }

    #[test]
    fn validate_ops_accepts_peer_op_shapes() {
        // P1-3 pad set & symbol attrs, P2-5 field placement (both top-level & inline)
        validate_ops(
            &[
                json!({"set": "U1.4", "size": [1.2, 0.8], "shape": "roundrect", "mask_margin": 0.05}),
                json!({"set": {"kind": "pad", "ref": "E13"}, "teardrop": true}),
                json!({"set": "R1", "dnp": true, "in_bom": false, "in_pos": false}),
            ],
            true,
            "/p/b.kicad_pcb",
        )
        .unwrap();

        validate_ops(
            &[
                json!({"set": "R1", "dnp": true, "in_bom": false, "on_board": false, "in_sim": true}),
                json!({"set": {"ref": "C5", "field": "Value"}, "at": [10, 20], "visible": true, "justify": "left"}),
                json!({"set": "C5", "field": "Value", "rot": 90}),
                json!({"set": {"ref": "C5", "field": "Value", "at": [10, 20], "visible": false}}),
                json!({"move": {"ref": "C5", "field": "Value"}, "by": [1.27, 0]}),
                json!({"move": "C5", "field": "Value", "to": [12.7, 25.4]}),
            ],
            false,
            "/p/b.kicad_sch",
        )
        .unwrap();

        // P1-1 atomic route & P1-4 shapes/text
        validate_ops(
            &[
                json!({"route": ["/SDA", "/SCL"], "atomic": true, "ripup": true, "budget": 30}),
                json!({"add": [{"shape": {"type": "rounded_rect", "layer": "Edge.Cuts", "from": [0, 0], "to": [30, 20], "radius": 2}}]}),
                json!({"add": [{"text": {"text": "REV 1", "at": [5, 5], "layer": "F.SilkS", "size": 1.2}}]}),
            ],
            true,
            "/p/b.kicad_pcb",
        )
        .unwrap();

        // Schematic text & pin-ref wires
        validate_ops(
            &[
                json!({"add": [{"text": {"text": "PSU", "at": [10, 10], "size": 1.5}}, {"wire": ["U1.1", [20, 20]]}]}),
            ],
            false,
            "/p/b.kicad_sch",
        )
        .unwrap();
    }

    #[test]
    fn build_split_report_computes_committed_through_and_resumable_ops() {
        let ops = vec![
            json!({"add": [{"symbol": {"lib": "Device:R", "ref": "R9", "at": [1, 2]}}]}),
            json!({"delete": {"kind": "symbol", "ref": "R1"}}),
            json!({"set": ["Q99"], "value": "1k"}),
            json!({"set": ["R2"], "value": "2k"}),
        ];
        // Split at op 2 (BeforeOp(2)), failed at op 3 (idx 2)
        let rep = build_split_report(&ops, 2, SplitState::BeforeOp(2), Some(true), vec![]).unwrap();
        assert_eq!(rep.committed_through, 1);
        assert_eq!(rep.failed_op, 3);
        assert_eq!(rep.saved, Some(true));
        assert_eq!(rep.dropped_op_indices, vec![2, 3, 4]);
        assert_eq!(rep.dropped_ops, ops[1..].to_vec());

        // Partial sheets in op 1, failed inside op 1 itself -> strips `{sheet: ...}` from dropped_ops[0]
        let mixed = vec![
            json!({"add": [{"sheet": {"name": "PSU", "file": "psu.kicad_sch", "at": [10, 10]}}, {"wire": [[0, 0], [5, 0]]}]}),
            json!({"set": "R1", "value": "10k"}),
        ];
        let rep2 = build_split_report(
            &mixed,
            0,
            SplitState::SheetsInOp { op: 1, only_sheets: false },
            Some(true),
            vec![],
        )
        .unwrap();
        assert_eq!(rep2.committed_through, 0);
        assert_eq!(rep2.partial_sheets_op, Some(1));
        assert_eq!(rep2.dropped_op_indices, vec![1, 2]);
        assert_eq!(rep2.dropped_ops[0], json!({"add": [{"wire": [[0, 0], [5, 0]]}]}));
        assert_eq!(rep2.dropped_ops[1], mixed[1]);

        // Mixed sheet+wire in op 1, then op 2 fails with NO settle in between -> op 1's uncommitted
        // wire is still preserved in dropped_ops[0] (sheets stripped)!
        let rep2b = build_split_report(
            &mixed,
            1,
            SplitState::SheetsInOp { op: 1, only_sheets: false },
            Some(true),
            vec![],
        )
        .unwrap();
        assert_eq!(rep2b.committed_through, 0);
        assert_eq!(rep2b.partial_sheets_op, Some(1));
        assert_eq!(rep2b.dropped_op_indices, vec![1, 2]);
        assert_eq!(rep2b.dropped_ops[0], json!({"add": [{"wire": [[0, 0], [5, 0]]}]}));
        assert_eq!(rep2b.dropped_ops[1], mixed[1]);

        // Pure sheet-only op 1, then op 2 fails -> committed_through == 1, dropped_ops == [op2]
        let sheet_only = vec![
            json!({"add": [{"sheet": {"name": "PSU", "file": "psu.kicad_sch", "at": [10, 10]}}]}),
            json!({"set": "R1", "value": "10k"}),
        ];
        let rep2c = build_split_report(
            &sheet_only,
            1,
            SplitState::SheetsInOp { op: 1, only_sheets: true },
            Some(true),
            vec![],
        )
        .unwrap();
        assert_eq!(rep2c.committed_through, 1);
        assert_eq!(rep2c.partial_sheets_op, None);
        assert_eq!(rep2c.dropped_op_indices, vec![2]);
        assert_eq!(rep2c.dropped_ops, vec![sheet_only[1].clone()]);

        // Non-transactional ops already applied before `failed_idx` are filtered out of `dropped_ops`!
        let with_nontx = vec![
            json!({"move": "R1", "by": [1, 0]}),
            json!({"find": "footprint"}),
            json!({"netclass": {"name": "PWR", "clearance": 0.3}}),
            json!({"set": "Q99", "value": "1k"}),
            json!({"netclass": {"name": "RF", "clearance": 0.2}}),
        ];
        let rep_ntx = build_split_report(
            &with_nontx,
            3,
            SplitState::BeforeOp(2),
            Some(true),
            vec!["netclass".into()],
        )
        .unwrap();
        assert_eq!(rep_ntx.committed_through, 1);
        // Op 3 (`netclass`, index 2 < failed_idx 3) is excluded because it already applied,
        // while op 5 (`netclass`, index 4 > failed_idx 3) has NOT run yet and stays in dropped_ops!
        assert_eq!(rep_ntx.dropped_op_indices, vec![2, 4, 5]);
        assert_eq!(rep_ntx.dropped_ops.len(), 3);
        assert_eq!(rep_ntx.dropped_ops[2]["netclass"]["name"], json!("RF"));

        // Inclusive commit through op 2 (e.g. place_footprint with ref/value), failed at op 3
        let rep3 = build_split_report(
            &ops,
            2,
            SplitState::ThroughOp(2),
            Some(true),
            vec!["import_netlist".into()],
        )
        .unwrap();
        assert_eq!(rep3.committed_through, 2);
        assert_eq!(rep3.dropped_op_indices, vec![3, 4]);
        assert_eq!(rep3.dropped_ops, ops[2..].to_vec());
        assert_eq!(rep3.already_applied, vec!["import_netlist"]);
    }

    #[test]
    fn check_rollback_delete_flags_deferred_and_missing_ids() {
        let ok = check_rollback_delete(
            &json!({"deleted_items": [{"id": {"value": "fp-1"}, "status": "IDS_OK"}]}),
            &["fp-1".into()],
        );
        assert!(ok.is_clean());
        assert_eq!(ok.deleted, vec!["fp-1"]);

        let def = check_rollback_delete(
            &json!({"deleted_items": [{"id": {"value": "fp-1"}, "status": "IDS_DEFERRED"}]}),
            &["fp-1".into(), "fp-2".into()],
        );
        assert!(!def.is_clean());
        assert_eq!(def.retained_or_uncertain, vec!["fp-1", "fp-2"]);
        assert_eq!(def.errors.len(), 2);
    }

    #[test]
    fn prepare_place_footprint_batch_flags_post_updates() {
        let (entries, has_post) = prepare_place_footprint_batch(
            &json!({"lib": "R_SMD:R_0603", "at": [10, 20]}),
            json!({}),
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert!(!has_post);

        let (entries2, has_post2) = prepare_place_footprint_batch(
            &json!([
                {"lib": "R_SMD:R_0603", "at": [10, 20]},
                {"lib": "TwistLock:TL6", "at": [30, 40], "ref": "J1", "value": "TL6"}
            ]),
            json!({}),
        )
        .unwrap();
        assert_eq!(entries2.len(), 2);
        assert!(has_post2);
        assert_eq!(entries2[1].lib, "TwistLock:TL6");
        assert_eq!(entries2[1].post["ref"], json!("J1"));
    }

    #[test]
    fn validate_corridor_requires_positive_gap_and_distinct_endpoints() {
        validate_corridor_op(&json!({
            "from": [139.6, 10.0],
            "to": [139.6, 12.0],
            "layer": "In2.Cu",
            "nets": ["CAM2_CLK_P", "CAM2_CLK_N"],
            "width": 0.1,
            "gap": 0.13
        }))
        .unwrap();

        let e = validate_corridor_op(&json!({
            "from": [10.0, 10.0],
            "to": [10.0, 10.0],
            "layer": "F.Cu",
            "net": "CLK"
        }))
        .unwrap_err();
        assert!(e.contains("distinct"), "{e}");

        let e = validate_corridor_op(&json!({
            "from": [10.0, 10.0],
            "to": [12.0, 10.0],
            "layer": "F.Cu",
            "net": "CLK",
            "gap": 0.0
        }))
        .unwrap_err();
        assert!(e.contains("gap must be positive"), "{e}");
    }
}
