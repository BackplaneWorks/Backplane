//! First-class `set` / `move` helpers for board pads (P1-3), symbol/footprint BOM/board/DNP
//! attributes (P1-3), and addressable schematic/footprint field placement (P2-5).
use super::*;

pub const SYMBOL_ATTR_KEYS: &[&str] = &["dnp", "in_bom", "on_board", "in_pos", "in_sim"];
pub const FOOTPRINT_ATTR_KEYS: &[&str] = &["dnp", "in_bom", "in_pos", "in_sim"];

pub const PAD_KEYS: &[&str] = &[
    "size",
    "shape",
    "roundrect_ratio",
    "corner_rounding_ratio",
    "chamfer_ratio",
    "teardrop",
    "mask_margin",
    "solder_mask_margin",
    "paste_margin",
    "solder_paste_margin",
    "paste_margin_ratio",
    "solder_paste_margin_ratio",
    "net",
    "rot",
    "angle",
    "at",
    "clearance",
    "copper_clearance",
    "drill",
    "locked",
    "raw",
];

pub const FIELD_MUT_KEYS: &[&str] = &[
    "at",
    "by",
    "to",
    "rot",
    "angle",
    "visible",
    "justify",
    "halign",
    "horizontal_alignment",
    "valign",
    "vertical_alignment",
    "text",
    "value",
    "size",
    "bold",
    "italic",
    "show_name",
    "layer",
    "raw",
];

// ---- numeric / enum helpers ----------------------------------------------------------------

fn checked_mm(key: &str, v: &Value, allow_negative: bool, allow_zero: bool) -> Result<f64, String> {
    let n = v
        .as_f64()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("{key} must be a finite number in mm"))?;
    if !allow_negative && n < 0.0 {
        return Err(format!("{key} must be non-negative (got {n} mm)"));
    }
    if !allow_zero && n == 0.0 {
        return Err(format!("{key} must be positive (got 0 mm)"));
    }
    if n.abs() * 1e6 > i32::MAX as f64 {
        return Err(format!("{key} is outside the supported range in mm"));
    }
    Ok(n)
}

fn size_pair(key: &str, v: &Value) -> Result<(f64, f64), String> {
    if let Some(d) = v.as_f64() {
        let d = checked_mm(key, &json!(d), false, false)?;
        return Ok((d, d));
    }
    let a = v
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| format!("{key} is [width, height] or a single diameter in mm"))?;
    let w = checked_mm(key, &a[0], false, false)?;
    let h = checked_mm(key, &a[1], false, false)?;
    Ok((w, h))
}

fn pad_shape_enum(s: &str) -> Result<&'static str, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "circle" | "circular" | "pss_circle" => Ok("PSS_CIRCLE"),
        "rect" | "rectangle" | "rectangular" | "pss_rectangle" => Ok("PSS_RECTANGLE"),
        "oval" | "oblong" | "pss_oval" => Ok("PSS_OVAL"),
        "trapezoid" | "pss_trapezoid" => Ok("PSS_TRAPEZOID"),
        "roundrect" | "round_rect" | "rounded_rect" | "rounded_rectangle" | "pss_roundrect" => {
            Ok("PSS_ROUNDRECT")
        }
        "chamfered_rect" | "chamferedrect" | "chamfered_rectangle" | "pss_chamferedrect" => {
            Ok("PSS_CHAMFEREDRECT")
        }
        "custom" | "pss_custom" => Ok("PSS_CUSTOM"),
        _ => Err(format!(
            "invalid pad shape `{s}`: expected circle, rect, oval, roundrect, chamfered_rect, trapezoid, or custom"
        )),
    }
}

pub(super) fn pad_shape_name(s: &str) -> Option<&'static str> {
    match s {
        "PSS_CIRCLE" => Some("circle"),
        "PSS_RECTANGLE" => Some("rect"),
        "PSS_OVAL" => Some("oval"),
        "PSS_TRAPEZOID" => Some("trapezoid"),
        "PSS_ROUNDRECT" => Some("roundrect"),
        "PSS_CHAMFEREDRECT" => Some("chamfered_rect"),
        "PSS_CUSTOM" => Some("custom"),
        _ => None,
    }
}

fn teardrop_mode_enum(s: &str) -> Result<&'static str, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "enabled" | "enable" | "on" | "true" | "ptm_enabled" => Ok("PTM_ENABLED"),
        "disabled" | "disable" | "off" | "false" | "ptm_disabled" => Ok("PTM_DISABLED"),
        _ => Err(format!(
            "invalid teardrop mode `{s}`: expected enabled or disabled"
        )),
    }
}

fn ensure_obj<'a>(v: &'a mut Value) -> &'a mut Map<String, Value> {
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().unwrap()
}

fn ensure_pad_copper_layers(pad: &mut Value) -> &mut Vec<Value> {
    let default_layer = pad["pad_stack"]["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|l| l.ends_with("_Cu"))
        .unwrap_or("BL_F_Cu")
        .to_string();
    let ps = ensure_obj(&mut pad["pad_stack"]);
    let entry = ps
        .entry("copper_layers".to_string())
        .or_insert_with(|| json!([]));
    if !entry.is_array() {
        *entry = json!([]);
    }
    let arr = entry.as_array_mut().unwrap();
    if arr.is_empty() {
        arr.push(json!({"layer": default_layer}));
    }
    arr
}

fn pad_outer_layer_keys(pad: &Value) -> Vec<&'static str> {
    let pty = pad["type"].as_str().unwrap_or("");
    let layers: Vec<&str> = pad["pad_stack"]["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let has_front = matches!(pty, "PT_PTH" | "PT_NPTH")
        || layers
            .iter()
            .any(|l| matches!(*l, "BL_F_Cu" | "BL_F_Mask" | "BL_F_Paste"))
        || pad["pad_stack"]["front_outer_layers"].is_object();
    let has_back = matches!(pty, "PT_PTH" | "PT_NPTH")
        || layers
            .iter()
            .any(|l| matches!(*l, "BL_B_Cu" | "BL_B_Mask" | "BL_B_Paste"))
        || pad["pad_stack"]["back_outer_layers"].is_object();
    let mut keys = Vec::new();
    if has_front {
        keys.push("front_outer_layers");
    }
    if has_back {
        keys.push("back_outer_layers");
    }
    if keys.is_empty() {
        keys.push("front_outer_layers");
    }
    keys
}

// ---- P1-3: Pad targeting & mutation --------------------------------------------------------

/// Parse a `"REF.PAD"` shorthand (e.g. `"U1.4"`, `"Q1.4"`, `"E13.1"`, `"U1.*"`) into `(ref, pad)`.
pub fn parse_pad_shorthand(s: &str) -> Option<(&str, &str)> {
    let s = s.trim();
    if s.chars().any(char::is_whitespace) {
        return None;
    }
    let (r, p) = s.rsplit_once('.')?;
    if r.is_empty() || p.is_empty() {
        return None;
    }
    Some((r, p))
}

/// Normalize a `set` / `find` target into a pad selector when it addresses pad(s) on a board.
/// Returns `Ok(Some(sel))` for pad targets (`"U1.4"`, `["U1.4", "U2.1"]`, `{"kind": "pad", ...}`,
/// `{"ref": "U1", "pad": "4"}`), `Ok(None)` for non-pad targets, or `Err(...)` for mixed targets.
pub fn pad_selector(target: &Value, board: bool) -> Result<Option<Value>, String> {
    if !board {
        return Ok(None);
    }
    match target {
        Value::String(s) => {
            if let Some((r, p)) = parse_pad_shorthand(s) {
                Ok(Some(json!({"kind": "pad", "ref": r, "pad": p})))
            } else {
                Ok(None)
            }
        }
        Value::Array(arr) if !arr.is_empty() => {
            let mut pairs = Vec::new();
            let mut non_pad = false;
            for item in arr {
                if let Some((r, p)) = item.as_str().and_then(parse_pad_shorthand) {
                    pairs.push(json!([r, p]));
                } else {
                    non_pad = true;
                }
            }
            if pairs.is_empty() {
                Ok(None)
            } else if non_pad {
                Err(
                    "cannot mix pad targets (e.g. \"U1.4\") and footprint refs in one set op"
                        .into(),
                )
            } else {
                Ok(Some(json!({"kind": "pad", "pairs": pairs})))
            }
        }
        Value::Object(o) => {
            if o.get("kind").and_then(Value::as_str) == Some("pad") {
                Ok(Some(target.clone()))
            } else if o.get("kind").is_none() && o.contains_key("pad") {
                let mut t = o.clone();
                t.insert("kind".into(), json!("pad"));
                Ok(Some(Value::Object(t)))
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}

/// Extract footprint references mentioned by a pad selector for DRC delta `touched` tracking.
/// Returns `None` when any wildcard or non-ref filter is present (so `touch_all` applies).
pub fn pad_touched_refs(sel: &Value) -> Option<Vec<String>> {
    if let Some(pairs) = sel["pairs"].as_array() {
        if pairs.is_empty() {
            return None;
        }
        let mut refs = Vec::new();
        for pair in pairs {
            let r = pair.get(0).and_then(Value::as_str)?;
            if r.is_empty() || r.contains(['*', '?']) {
                return None;
            }
            refs.push(r.to_string());
        }
        refs.sort();
        refs.dedup();
        return Some(refs);
    }
    match &sel["ref"] {
        Value::String(r) if !r.is_empty() && !r.contains(['*', '?']) => Some(vec![r.clone()]),
        Value::Array(a) if !a.is_empty() => {
            let mut refs = Vec::new();
            for item in a {
                let r = item.as_str()?;
                if r.is_empty() || r.contains(['*', '?']) {
                    return None;
                }
                refs.push(r.to_string());
            }
            refs.sort();
            refs.dedup();
            Some(refs)
        }
        _ => None,
    }
}

/// Match a `pad_row` against a pad selector (supporting both exact `(ref, pad)` pairs from
/// `["U1.4", "U2.1"]` and standard `matches()` selector fields).
pub fn pad_matches(sel: &Value, pad_row: &Value) -> bool {
    let Some(o) = sel.as_object() else {
        return true;
    };
    if let Some(pairs) = o.get("pairs").and_then(Value::as_array) {
        let r = pad_row["ref"].as_str().unwrap_or("");
        let p = pad_row["pad"].as_str().unwrap_or("");
        let pair_hit = pairs.iter().any(|pair| {
            let (Some(wr), Some(wp)) = (
                pair.get(0).and_then(Value::as_str),
                pair.get(1).and_then(Value::as_str),
            ) else {
                return false;
            };
            glob(wr, r) && glob(wp, p)
        });
        if !pair_hit {
            return false;
        }
        let mut rest = o.clone();
        rest.remove("pairs");
        return matches(&Value::Object(rest), pad_row);
    }
    matches(sel, pad_row)
}

/// Enrich a `pad_rows` entry with `shape`, `teardrop`, `mask_margin`, and `paste_margin`
/// whenever present on the raw KiCad `Pad` item, while leaving minimal pads untouched.
pub fn enrich_pad_row(pad: &Value, row: &mut Value) {
    let st = &pad["pad_stack"];
    let c = &st["copper_layers"][0];
    if let Some(shape) = c["shape"].as_str().and_then(pad_shape_name) {
        row["shape"] = json!(shape);
    }
    if let Some(mode) = pad["teardrop"]["mode"].as_str() {
        match mode {
            "PTM_ENABLED" => row["teardrop"] = json!(true),
            "PTM_DISABLED" => row["teardrop"] = json!(false),
            _ => {}
        }
    }
    for outer_key in ["front_outer_layers", "back_outer_layers"] {
        let outer = &st[outer_key];
        if row.get("mask_margin").is_none()
            && outer["solder_mask_settings"]["solder_mask_margin"].is_object()
        {
            row["mask_margin"] = json!(mm(
                &outer["solder_mask_settings"]["solder_mask_margin"]["value_nm"]
            ));
        }
        if row.get("paste_margin").is_none()
            && outer["solder_paste_settings"]["solder_paste_margin"].is_object()
        {
            row["paste_margin"] = json!(mm(
                &outer["solder_paste_settings"]["solder_paste_margin"]["value_nm"]
            ));
        }
    }
}

fn pad_row_single(fp_ref: &str, p: &Value) -> Value {
    let st = &p["pad_stack"];
    let c = &st["copper_layers"][0];
    let layer = if p["type"] == "PT_PTH" {
        "*.Cu".to_string()
    } else {
        st["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|l| l.ends_with("_Cu"))
            .map(layer_name)
            .unwrap_or_default()
    };
    let mut row = json!({
        "id": p["id"]["value"].as_str().unwrap_or(""),
        "ref": fp_ref,
        "pad": p["number"].as_str().unwrap_or(""),
        "net": p["net"]["name"].as_str().unwrap_or(""),
        "at": xy(&p["position"]),
        "pin": p["symbol_pin"]["name"].as_str().unwrap_or("")
    });
    if c["size"].is_object() {
        row["size"] = json!([mm(&c["size"]["x_nm"]), mm(&c["size"]["y_nm"])]);
        row["rot"] = json!(st["angle"]["value_degrees"].as_f64().unwrap_or(0.0));
        row["layer"] = json!(layer);
    }
    enrich_pad_row(p, &mut row);
    row
}

fn apply_pad_teardrop(pad: &mut Value, v: &Value) -> Result<(), String> {
    let td = ensure_obj(&mut pad["teardrop"]);
    match v {
        Value::Bool(b) => {
            td.insert(
                "mode".into(),
                json!(if *b { "PTM_ENABLED" } else { "PTM_DISABLED" }),
            );
            Ok(())
        }
        Value::String(s) => {
            td.insert("mode".into(), json!(teardrop_mode_enum(s)?));
            Ok(())
        }
        Value::Object(o) => {
            let mut explicit_mode = false;
            for (k, val) in o {
                match k.as_str() {
                    "enabled" => {
                        let b = val
                            .as_bool()
                            .ok_or("teardrop.enabled must be a boolean")?;
                        td.insert(
                            "mode".into(),
                            json!(if b { "PTM_ENABLED" } else { "PTM_DISABLED" }),
                        );
                        explicit_mode = true;
                    }
                    "mode" => {
                        let s = val.as_str().ok_or("teardrop.mode must be text")?;
                        td.insert("mode".into(), json!(teardrop_mode_enum(s)?));
                        explicit_mode = true;
                    }
                    "curved_edges" => {
                        let b = val
                            .as_bool()
                            .ok_or("teardrop.curved_edges must be a boolean")?;
                        td.insert("curved_edges".into(), json!(b));
                    }
                    "allow_multiple_track_segments" | "allow_two_tracks" => {
                        let b = val
                            .as_bool()
                            .ok_or_else(|| format!("teardrop.{k} must be a boolean"))?;
                        td.insert("allow_multiple_track_segments".into(), json!(b));
                    }
                    "prefer_zone_connection" => {
                        let b = val
                            .as_bool()
                            .ok_or("teardrop.prefer_zone_connection must be a boolean")?;
                        td.insert("prefer_zone_connection".into(), json!(b));
                    }
                    "max_length" => {
                        let d = checked_mm("teardrop.max_length", val, false, false)?;
                        td.insert("max_length".into(), json!({"value_nm": nm(d)}));
                    }
                    "max_width" => {
                        let d = checked_mm("teardrop.max_width", val, false, false)?;
                        td.insert("max_width".into(), json!({"value_nm": nm(d)}));
                    }
                    "best_length_ratio" | "best_width_ratio" | "max_track_width_ratio" => {
                        let r = val
                            .as_f64()
                            .filter(|x| x.is_finite() && *x >= 0.0)
                            .ok_or_else(|| {
                                format!("teardrop.{k} must be a non-negative finite number")
                            })?;
                        td.insert(k.clone(), json!(r));
                    }
                    other => {
                        return Err(format!(
                            "unknown teardrop key `{other}`: expected enabled, mode, curved_edges, allow_multiple_track_segments, prefer_zone_connection, max_length, max_width, best_length_ratio, best_width_ratio, or max_track_width_ratio"
                        ));
                    }
                }
            }
            if !explicit_mode && !td.contains_key("mode") {
                td.insert("mode".into(), json!("PTM_ENABLED"));
            }
            Ok(())
        }
        _ => Err(
            "teardrop must be a boolean, \"enabled\"/\"disabled\", or an object of teardrop settings"
                .into(),
        ),
    }
}

/// Apply `set` keys (`size`, `shape`, `teardrop`, `mask_margin`, `paste_margin`, `net`, ...)
/// to a single raw KiCad `Pad` item.
pub fn apply_pad(pad: &mut Value, with: &Value) -> Result<(), String> {
    let Some(o) = with.as_object() else {
        return Err("with is an object of pad keys".into());
    };
    if o.is_empty() {
        return Err(format!(
            "pad set requires at least one key ({})",
            PAD_KEYS.join(", ")
        ));
    }
    for (k, v) in o {
        match k.as_str() {
            "raw" => merge(pad, v),
            "size" => {
                let (w, h) = size_pair("pad.size", v)?;
                let sz = to_xy(w, h);
                for layer in ensure_pad_copper_layers(pad) {
                    layer["size"] = sz.clone();
                }
            }
            "shape" => {
                let s = v.as_str().ok_or("pad.shape must be text")?;
                let en = pad_shape_enum(s)?;
                for layer in ensure_pad_copper_layers(pad) {
                    layer["shape"] = json!(en);
                }
            }
            "roundrect_ratio" | "corner_rounding_ratio" => {
                let r = v
                    .as_f64()
                    .filter(|x| x.is_finite() && (0.0..=0.5).contains(x))
                    .ok_or_else(|| format!("pad.{k} must be a number in 0.0..=0.5"))?;
                for layer in ensure_pad_copper_layers(pad) {
                    layer["corner_rounding_ratio"] = json!(r);
                }
            }
            "chamfer_ratio" => {
                let r = v
                    .as_f64()
                    .filter(|x| x.is_finite() && (0.0..=0.5).contains(x))
                    .ok_or("pad.chamfer_ratio must be a number in 0.0..=0.5")?;
                for layer in ensure_pad_copper_layers(pad) {
                    layer["chamfer_ratio"] = json!(r);
                }
            }
            "teardrop" => apply_pad_teardrop(pad, v)?,
            "mask_margin" | "solder_mask_margin" => {
                let d = checked_mm(k, v, true, true)?;
                let outer_keys = pad_outer_layer_keys(pad);
                let ps = ensure_obj(&mut pad["pad_stack"]);
                for ok in outer_keys {
                    let outer = ensure_obj(ps.entry(ok.to_string()).or_insert_with(|| json!({})));
                    let sm = ensure_obj(
                        outer
                            .entry("solder_mask_settings".to_string())
                            .or_insert_with(|| json!({})),
                    );
                    sm.insert("solder_mask_margin".into(), json!({"value_nm": nm(d)}));
                }
            }
            "paste_margin" | "solder_paste_margin" => {
                let d = checked_mm(k, v, true, true)?;
                let outer_keys = pad_outer_layer_keys(pad);
                let ps = ensure_obj(&mut pad["pad_stack"]);
                for ok in outer_keys {
                    let outer = ensure_obj(ps.entry(ok.to_string()).or_insert_with(|| json!({})));
                    let sp = ensure_obj(
                        outer
                            .entry("solder_paste_settings".to_string())
                            .or_insert_with(|| json!({})),
                    );
                    sp.insert("solder_paste_margin".into(), json!({"value_nm": nm(d)}));
                }
            }
            "paste_margin_ratio" | "solder_paste_margin_ratio" => {
                let r = v
                    .as_f64()
                    .filter(|x| x.is_finite())
                    .ok_or_else(|| format!("pad.{k} must be a finite ratio"))?;
                let outer_keys = pad_outer_layer_keys(pad);
                let ps = ensure_obj(&mut pad["pad_stack"]);
                for ok in outer_keys {
                    let outer = ensure_obj(ps.entry(ok.to_string()).or_insert_with(|| json!({})));
                    let sp = ensure_obj(
                        outer
                            .entry("solder_paste_settings".to_string())
                            .or_insert_with(|| json!({})),
                    );
                    sp.insert("solder_paste_margin_ratio".into(), json!({"value": r}));
                }
            }
            "net" => {
                let s = v.as_str().ok_or("pad.net must be a net name string")?;
                pad["net"] = json!({"name": s});
            }
            "rot" | "angle" => {
                let deg = v
                    .as_f64()
                    .filter(|x| x.is_finite())
                    .ok_or_else(|| format!("pad.{k} must be degrees"))?;
                ensure_obj(&mut pad["pad_stack"])
                    .insert("angle".into(), json!({"value_degrees": deg}));
            }
            "at" => pad["position"] = point(v, "pad.at")?,
            "clearance" | "copper_clearance" => {
                let d = checked_mm(k, v, false, true)?;
                pad["copper_clearance_override"] = json!({"value_nm": nm(d)});
            }
            "drill" => {
                let (w, h) = size_pair("pad.drill", v)?;
                let ps = ensure_obj(&mut pad["pad_stack"]);
                let drill = ensure_obj(ps.entry("drill".to_string()).or_insert_with(|| json!({})));
                drill.insert("diameter".into(), to_xy(w, h));
            }
            "locked" => {
                let b = v.as_bool().ok_or("pad.locked must be a boolean")?;
                pad["locked"] = json!(if b { "LS_LOCKED" } else { "LS_UNLOCKED" });
            }
            other => {
                return Err(format!(
                    "pad has no settable `{other}` (valid: size, shape, roundrect_ratio, chamfer_ratio, teardrop, mask_margin, paste_margin, paste_margin_ratio, net, rot, at, clearance, drill, locked, raw)"
                ));
            }
        }
    }
    Ok(())
}

/// Mutate all pads matching `sel` across `footprints`, updating each owning footprint's
/// `definition.items` once and returning `(modified_footprints, updated_pad_rows)`.
pub fn apply_pads_on_footprints(
    footprints: Vec<(Value, Value)>,
    sel: &Value,
    with: &Value,
) -> Result<(Vec<(Value, Value)>, Vec<Value>), String> {
    let mut modified_fps = Vec::new();
    let mut updated_rows = Vec::new();
    let mut matched_pairs: Vec<(String, String)> = Vec::new();

    for (mut fp, sheet) in footprints {
        let fp_ref = text3(&fp["reference_field"]).to_string();
        let mut fp_changed = false;
        if let Some(items) = fp["definition"]["items"].as_array_mut() {
            for item in items.iter_mut() {
                if !item["@type"]
                    .as_str()
                    .is_some_and(|t| t.ends_with(".Pad"))
                {
                    continue;
                }
                let before = pad_row_single(&fp_ref, item);
                if !pad_matches(sel, &before) {
                    continue;
                }
                let pad_num = before["pad"].as_str().unwrap_or("").to_string();
                apply_pad(item, with)?;
                fp_changed = true;
                matched_pairs.push((fp_ref.clone(), pad_num));
                let mut after = pad_row_single(&fp_ref, item);
                if let Some(o) = after.as_object_mut() {
                    if o.get("pin").and_then(Value::as_str) == Some("") {
                        o.remove("pin");
                    }
                }
                updated_rows.push(after);
            }
        }
        if fp_changed {
            modified_fps.push((fp, sheet));
        }
    }

    if updated_rows.is_empty() {
        return Err(format!("nothing matches {sel}"));
    }

    // Typo protection: every explicit non-glob (ref, pad) pair in `pairs` must have matched.
    if let Some(pairs) = sel["pairs"].as_array() {
        for pair in pairs {
            let (Some(wr), Some(wp)) = (
                pair.get(0).and_then(Value::as_str),
                pair.get(1).and_then(Value::as_str),
            ) else {
                continue;
            };
            if !wr.contains(['*', '?'])
                && !wp.contains(['*', '?'])
                && !matched_pairs.iter().any(|(r, p)| r == wr && p == wp)
            {
                return Err(format!("no pad `{wr}.{wp}`"));
            }
        }
    }
    if let Some(want_refs) = sel["ref"].as_array() {
        for wr in want_refs
            .iter()
            .filter_map(Value::as_str)
            .filter(|w| !w.contains(['*', '?']))
        {
            if !matched_pairs.iter().any(|(r, _)| r == wr) {
                return Err(format!("no matching pad on footprint `{wr}`"));
            }
        }
    }

    Ok((modified_fps, updated_rows))
}

/// Inspect KiCad's `UpdateItems` response (`updated_items`) after updating owning footprints for a
/// pad `set`, indexing KiCad's serialized pads by pad KIID (falling back to ordered `(ref, pad)`
/// only when a pad has no KIID) so multi-pad pins (e.g. multiple shield tabs sharing one pad
/// number) never collide. Flags any requested fields (`size`, `shape`, `teardrop`, `mask_margin`,
/// `paste_margin`, `net`) that KiCad did not persist, and marks missing/deferred readbacks
/// explicitly instead of presenting expected values as confirmed actuals.
pub fn extract_pad_readback(
    updated_items: &[Value],
    expected_rows: &[Value],
    with: &Value,
) -> (Vec<Value>, Vec<String>) {
    let mut actual_by_id: std::collections::HashMap<String, Value> =
        std::collections::HashMap::new();
    let mut actual_by_ref_pad: std::collections::HashMap<
        (String, String),
        std::collections::VecDeque<Value>,
    > = std::collections::HashMap::new();
    let mut deferred_refs: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut deferred_anonymous = false;

    for entry in updated_items {
        if entry["status"]["code"].as_str() == Some("ISC_DEFERRED") {
            let dref = text3(&entry["item"]["reference_field"]);
            if !dref.is_empty() {
                deferred_refs.insert(dref.to_string());
            } else {
                deferred_anonymous = true;
            }
            continue;
        }
        let item = &entry["item"];
        if !item["definition"]["items"].is_array() {
            continue;
        }
        for pr in pad_rows(item) {
            let pid = pr["id"].as_str().unwrap_or("").to_string();
            let r = pr["ref"].as_str().unwrap_or("").to_string();
            let p = pr["pad"].as_str().unwrap_or("").to_string();
            if !pid.is_empty() {
                actual_by_id.insert(pid, pr);
            } else {
                actual_by_ref_pad.entry((r, p)).or_default().push_back(pr);
            }
        }
    }

    let strip_output = |mut v: Value| -> Value {
        if let Some(o) = v.as_object_mut() {
            o.remove("id");
            if o.get("pin").and_then(Value::as_str) == Some("") {
                o.remove("pin");
            }
        }
        v
    };

    let check_keys: Vec<&str> = with
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, _)| match k.as_str() {
            "size" => Some("size"),
            "shape" => Some("shape"),
            "teardrop" => Some("teardrop"),
            "mask_margin" | "solder_mask_margin" => Some("mask_margin"),
            "paste_margin" | "solder_paste_margin" => Some("paste_margin"),
            "net" => Some("net"),
            _ => None,
        })
        .collect();

    let mut out = Vec::with_capacity(expected_rows.len());
    let mut warnings = Vec::new();
    for exp in expected_rows {
        let exp_id = exp["id"].as_str().unwrap_or("");
        let r = exp["ref"].as_str().unwrap_or("").to_string();
        let p = exp["pad"].as_str().unwrap_or("").to_string();
        let id_tag = if exp_id.is_empty() {
            String::new()
        } else {
            format!(" ({exp_id})")
        };

        let found = if !exp_id.is_empty() {
            actual_by_id.get(exp_id).cloned()
        } else {
            actual_by_ref_pad
                .get_mut(&(r.clone(), p.clone()))
                .and_then(|q| q.pop_front())
        };

        if let Some(act) = found {
            for &ck in &check_keys {
                if let Some(want) = exp.get(ck) {
                    let got = act.get(ck);
                    if !got.is_some_and(|g| same(want, g)) {
                        warnings.push(format!(
                            "{r}.{p}{id_tag}: `{ck}` requested {want}, KiCad readback has {}",
                            got.map(Value::to_string).unwrap_or_else(|| "none".into())
                        ));
                    }
                }
            }
            out.push(strip_output(act));
        } else {
            let mut row = strip_output(exp.clone());
            let is_deferred = deferred_refs.contains(&r) || deferred_anonymous;
            if is_deferred {
                row["deferred"] = json!(true);
                row["unconfirmed"] = json!(true);
                warnings.push(format!(
                    "{r}.{p}{id_tag}: update deferred (co-edit in progress); readback pending until the edit merges"
                ));
            } else {
                row["unconfirmed"] = json!(true);
                warnings.push(format!(
                    "{r}.{p}{id_tag}: missing from KiCad UpdateItems readback (not confirmed)"
                ));
            }
            out.push(row);
        }
    }
    (out, warnings)
}

// ---- P1-3: Schematic symbol & footprint attributes -----------------------------------------

/// Apply one attribute key (`dnp`, `in_bom`, `on_board`, `in_pos`, `in_sim`) to a raw
/// `SchematicSymbolInstance` (`"symbol"`) or `FootprintInstance` (`"footprint"`).
/// Returns `Ok(true)` if handled, `Ok(false)` if not an attribute key.
pub fn apply_item_attr(kind: &str, raw: &mut Value, key: &str, val: &Value) -> Result<bool, String> {
    if !matches!(kind, "symbol" | "footprint") {
        return Ok(false);
    }
    let (proto_key, invert) = match key {
        "dnp" => ("do_not_populate", false),
        "in_bom" => ("exclude_from_bill_of_materials", true),
        "on_board" => {
            if kind == "footprint" {
                return Err(
                    "on_board applies to schematic symbols, not board footprints".into(),
                );
            }
            ("exclude_from_board", true)
        }
        "in_pos" => ("exclude_from_position_files", true),
        "in_sim" => ("exclude_from_simulation", true),
        _ => return Ok(false),
    };
    let b = val
        .as_bool()
        .ok_or_else(|| format!("{key} must be a boolean (true or false)"))?;
    let proto_val = if invert { !b } else { b };
    let attrs = ensure_obj(&mut raw["attributes"]);
    attrs.insert(proto_key.into(), json!(proto_val));
    Ok(true)
}

/// Apply optional `dnp`, `in_bom`, `on_board`, `in_pos`, `in_sim` from an `add {symbol: {...}}` spec.
pub fn apply_symbol_attrs_from_spec(raw: &mut Value, spec: &Value) -> Result<(), String> {
    let Some(o) = spec.as_object() else {
        return Ok(());
    };
    for &k in SYMBOL_ATTR_KEYS {
        if let Some(v) = o.get(k) {
            apply_item_attr("symbol", raw, k, v)?;
        }
    }
    Ok(())
}

/// Surface non-default BOM/board/DNP/position/simulation attributes on `symbol` and `footprint` rows.
/// Keeping default values omitted preserves compact rows and existing exact-row assertions, while
/// `default_attr_value` lets selectors query defaults (e.g. `find {kind: "symbol", dnp: false}`).
pub fn enrich_item_attrs(kind: &str, raw: &Value, row: &mut Value) {
    let Some(a) = raw["attributes"].as_object() else {
        return;
    };
    if a.get("do_not_populate").and_then(Value::as_bool) == Some(true) {
        row["dnp"] = json!(true);
    }
    if a.get("exclude_from_bill_of_materials").and_then(Value::as_bool) == Some(true) {
        row["in_bom"] = json!(false);
    }
    if kind == "symbol" && a.get("exclude_from_board").and_then(Value::as_bool) == Some(true) {
        row["on_board"] = json!(false);
    }
    if a.get("exclude_from_position_files").and_then(Value::as_bool) == Some(true) {
        row["in_pos"] = json!(false);
    }
    if a.get("exclude_from_simulation").and_then(Value::as_bool) == Some(true) {
        row["in_sim"] = json!(false);
    }
}

/// Default boolean value for symbol/footprint attribute keys when omitted from a compact row.
pub fn default_attr_value(row: &Value, key: &str) -> Option<bool> {
    // Only applies to symbol/footprint rows (which have `ref` and are not pad rows).
    if row.get("ref").is_none() || row.get("pad").is_some() {
        return None;
    }
    match key {
        "dnp" => Some(false),
        "in_bom" => Some(true),
        "on_board" if row.get("lib").is_some() || row.get("sheet").is_some() => Some(true),
        "in_pos" => Some(true),
        "in_sim" => Some(true),
        _ => None,
    }
}

// ---- P2-5: Addressable schematic (and board) field placement -------------------------------

/// Parsed field-targeted `set` or `move` op.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldOp {
    pub parent_sel: Value,
    pub field_names: Vec<String>,
    pub with: Map<String, Value>,
    pub by: Option<(f64, f64)>,
}

/// Result of applying a [`FieldOp`] to one owning symbol or footprint.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldApplyResult {
    /// Whether the footprint's `definition` body changed (true for board custom fields).
    pub body: bool,
    /// Compact updated field rows (one per targeted field).
    pub rows: Vec<Value>,
    /// Schematic `(ref, field_name, new_text)` expectations when text changed.
    pub expect: Vec<(String, String, String)>,
}

fn parse_field_names(v: &Value) -> Result<Vec<String>, String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Ok(vec![s.trim().to_string()]),
        Value::Array(a) if !a.is_empty() => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| "field list entries must be non-empty field names".to_string())
            })
            .collect(),
        _ => Err("field must be a non-empty field name or list of field names".into()),
    }
}

/// Detect and parse an addressable field placement op (`set` or `move`).
///
/// Accepts all four natural forms:
/// 1. `{"set": {"ref": "C5", "field": "Value"}, "at": [x, y], "rot": 0, "visible": true, "justify": "left"}`
/// 2. `{"set": {"ref": "C5", "field": "Value", "at": [x, y], "rot": 0, "visible": true, "justify": "left"}}`
/// 3. `{"set": "C5", "field": "Value", "at": [x, y], "rot": 0, "visible": true, "justify": "left"}`
/// 4. `{"move": {"ref": "C5", "field": "Value"}, "by": [dx, dy]}` or `{"move": "C5", "field": "Value", "to": [x, y]}`
pub fn extract_field_op(verb: &str, op: &Value, board: bool) -> Result<Option<FieldOp>, String> {
    if !matches!(verb, "set" | "move") {
        return Ok(None);
    }
    let Some(op_obj) = op.as_object() else {
        return Ok(None);
    };
    let target = &op[verb];
    let target_field = target.as_object().and_then(|o| o.get("field"));
    let top_field = op_obj.get("field");
    let Some(field_val) = target_field.or(top_field) else {
        return Ok(None);
    };
    let field_names = parse_field_names(field_val)?;

    let mut with = Map::new();
    let mut by_val: Option<Value> = None;

    let pure_inline = op_obj.len() == 1
        && target
            .as_object()
            .is_some_and(|o| o.contains_key("ref") || o.contains_key("id"));

    let parent_sel = if let Some(t_obj) = target.as_object() {
        let mut sel = Map::new();
        for (k, v) in t_obj {
            if k == "field" {
                continue;
            }
            if k == "by" {
                by_val = Some(v.clone());
            } else if k == "to" {
                with.insert("at".into(), v.clone());
            } else if matches!(k.as_str(), "value" | "layer") {
                if pure_inline {
                    with.insert(k.clone(), v.clone());
                } else {
                    sel.insert(k.clone(), v.clone());
                }
            } else if k == "raw" {
                if v.is_object() {
                    with.insert(k.clone(), v.clone());
                } else {
                    sel.insert(k.clone(), v.clone());
                }
            } else if FIELD_MUT_KEYS.contains(&k.as_str()) {
                with.insert(k.clone(), v.clone());
            } else {
                sel.insert(k.clone(), v.clone());
            }
        }
        let default_kind = if board { "footprint" } else { "symbol" };
        if !sel.contains_key("kind") {
            sel.insert("kind".into(), json!(default_kind));
        } else {
            let k = sel["kind"].as_str().unwrap_or("");
            if k != default_kind {
                return Err(format!(
                    "field targeting applies to `{default_kind}` items, not `{k}`"
                ));
            }
        }
        Value::Object(sel)
    } else {
        selector(target, board)
    };

    for (k, v) in op_obj {
        if k == verb || k == "field" || k == "sheet" {
            continue;
        }
        if k == "by" {
            by_val = Some(v.clone());
        } else if k == "to" {
            with.insert("at".into(), v.clone());
        } else {
            with.insert(k.clone(), v.clone());
        }
    }

    let by = match by_val {
        Some(ref b) => Some(pair(b).ok_or("by is [dx, dy] in mm")?),
        None => None,
    };

    if with.is_empty() && by.is_none() {
        return Err(
            "field set/move takes at, by, to, rot, visible, justify, text, size, bold, italic, or show_name"
                .into(),
        );
    }

    Ok(Some(FieldOp {
        parent_sel,
        field_names,
        with,
        by,
    }))
}

/// Parse `justify` into `(Option<HorizontalAlignment>, Option<VerticalAlignment>)`.
/// Accepts strings (`"left"`, `"right"`, `"center"`, `"top"`, `"bottom"`, `"left top"`,
/// `"HA_LEFT"`, `"VA_BOTTOM"`), arrays (`["left", "bottom"]`), or objects (`{"h": "left", "v": "top"}`).
pub fn parse_justify(v: &Value) -> Result<(Option<&'static str>, Option<&'static str>), String> {
    let mut h: Option<&'static str> = None;
    let mut va: Option<&'static str> = None;

    let mut apply_token = |tok: &str, force_axis: Option<char>| -> Result<(), String> {
        let t = tok.trim().to_ascii_lowercase();
        if t.is_empty() {
            return Ok(());
        }
        match (force_axis, t.as_str()) {
            (_, "ha_left" | "left") | (Some('h'), "l") => h = Some("HA_LEFT"),
            (_, "ha_right" | "right") | (Some('h'), "r") => h = Some("HA_RIGHT"),
            (_, "ha_center") | (Some('h'), "center" | "centre" | "middle" | "c") => {
                h = Some("HA_CENTER")
            }
            (_, "va_top" | "top") | (Some('v'), "t") => va = Some("VA_TOP"),
            (_, "va_bottom" | "bottom") | (Some('v'), "b") => va = Some("VA_BOTTOM"),
            (_, "va_center" | "middle") | (Some('v'), "center" | "centre" | "c") => {
                va = Some("VA_CENTER")
            }
            (None, "center" | "centre") => {
                // First "center" sets horizontal; a second "center" (e.g. "center center") sets vertical too.
                if h.is_none() {
                    h = Some("HA_CENTER");
                } else {
                    va = Some("VA_CENTER");
                }
            }
            _ => {
                return Err(format!(
                    "invalid justify `{tok}`: expected left, center, right, top, middle, or bottom"
                ));
            }
        }
        Ok(())
    };

    match v {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(
                    "justify cannot be empty (expected left, center, right, top, middle, or bottom)"
                        .into(),
                );
            }
            // Preserve raw enum names like HA_LEFT / VA_BOTTOM without splitting on `_`.
            if trimmed.to_ascii_uppercase().starts_with("HA_")
                || trimmed.to_ascii_uppercase().starts_with("VA_")
            {
                apply_token(trimmed, None)?;
            } else {
                for tok in trimmed.split(|c: char| c.is_whitespace() || matches!(c, ',' | '-' | '_' | '/')) {
                    if !tok.is_empty() {
                        apply_token(tok, None)?;
                    }
                }
            }
        }
        Value::Array(arr) if !arr.is_empty() => {
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or("justify array entries must be strings")?;
                apply_token(s, None)?;
            }
        }
        Value::Object(o) => {
            for (k, val) in o {
                let s = val.as_str().ok_or("justify object values must be strings")?;
                match k.as_str() {
                    "h" | "horiz" | "horizontal" | "horizontal_alignment" => {
                        apply_token(s, Some('h'))?
                    }
                    "v" | "vert" | "vertical" | "vertical_alignment" => {
                        apply_token(s, Some('v'))?
                    }
                    other => {
                        return Err(format!(
                            "unknown justify key `{other}`: expected h/horizontal and/or v/vertical"
                        ));
                    }
                }
            }
        }
        _ => {
            return Err(
                "justify must be a string (e.g. \"left\", \"right top\"), [h, v] list, or {h, v} object"
                    .into(),
            );
        }
    }

    if h.is_none() && va.is_none() {
        return Err(
            "justify must specify at least one of left, center, right, top, middle, bottom".into(),
        );
    }
    Ok((h, va))
}

fn canonical_builtin_field(name: &str) -> Option<(&'static str, &'static str)> {
    match name.trim().to_ascii_lowercase().as_str() {
        "reference" | "ref" => Some(("reference_field", "Reference")),
        "value" => Some(("value_field", "Value")),
        "footprint" => Some(("footprint_field", "Footprint")),
        "datasheet" => Some(("datasheet_field", "Datasheet")),
        "description" => Some(("description_field", "Description")),
        _ => None,
    }
}

fn justify_row(attrs: &Value) -> Option<Value> {
    let h = match attrs["horizontal_alignment"].as_str().unwrap_or("") {
        "HA_LEFT" => Some("left"),
        "HA_CENTER" => Some("center"),
        "HA_RIGHT" => Some("right"),
        _ => None,
    };
    let v = match attrs["vertical_alignment"].as_str().unwrap_or("") {
        "VA_TOP" => Some("top"),
        "VA_CENTER" => Some("center"),
        "VA_BOTTOM" => Some("bottom"),
        _ => None,
    };
    match (h, v) {
        (Some(h), Some(v)) => Some(json!([h, v])),
        (Some(h), None) => Some(json!(h)),
        (None, Some(v)) => Some(json!(v)),
        (None, None) => None,
    }
}

fn apply_common_text_attrs(
    text_obj: &mut Value,
    fallback_pos: &Value,
    with: &Map<String, Value>,
    by: Option<(f64, f64)>,
    set_visible: &mut Option<bool>,
    set_text: &mut Option<String>,
    moved: &mut bool,
) -> Result<(), String> {
    if let Some((dx, dy)) = by {
        let base = if text_obj["position"].is_object() {
            &text_obj["position"]
        } else {
            fallback_pos
        };
        let (x, y) = (mm(&base["x_nm"]), mm(&base["y_nm"]));
        text_obj["position"] = to_xy(x + dx, y + dy);
        *moved = true;
    }

    for (k, v) in with {
        match k.as_str() {
            "at" => {
                text_obj["position"] = point(v, "field.at")?;
                *moved = true;
            }
            "rot" | "angle" => {
                let deg = v
                    .as_f64()
                    .filter(|x| x.is_finite())
                    .ok_or_else(|| format!("field.{k} must be degrees"))?;
                ensure_obj(&mut text_obj["attributes"])
                    .insert("angle".into(), json!({"value_degrees": deg}));
            }
            "visible" => {
                let b = v.as_bool().ok_or("field.visible must be a boolean")?;
                ensure_obj(&mut text_obj["attributes"]).insert("visible".into(), json!(b));
                *set_visible = Some(b);
            }
            "justify" => {
                let (h, va) = parse_justify(v)?;
                let attrs = ensure_obj(&mut text_obj["attributes"]);
                if let Some(h) = h {
                    attrs.insert("horizontal_alignment".into(), json!(h));
                }
                if let Some(va) = va {
                    attrs.insert("vertical_alignment".into(), json!(va));
                }
            }
            "halign" | "horizontal_alignment" => {
                let s = v.as_str().ok_or_else(|| format!("field.{k} must be text"))?;
                let (h, _) = parse_justify(&json!({"h": s}))?;
                if let Some(h) = h {
                    ensure_obj(&mut text_obj["attributes"])
                        .insert("horizontal_alignment".into(), json!(h));
                }
            }
            "valign" | "vertical_alignment" => {
                let s = v.as_str().ok_or_else(|| format!("field.{k} must be text"))?;
                let (_, va) = parse_justify(&json!({"v": s}))?;
                if let Some(va) = va {
                    ensure_obj(&mut text_obj["attributes"])
                        .insert("vertical_alignment".into(), json!(va));
                }
            }
            "text" | "value" => {
                let s = v
                    .as_str()
                    .ok_or_else(|| format!("field.{k} must be text"))?
                    .to_string();
                text_obj["text"] = json!(s);
                *set_text = Some(s);
            }
            "size" => {
                let (w, h) = size_pair("field.size", v)?;
                ensure_obj(&mut text_obj["attributes"]).insert("size".into(), to_xy(w, h));
            }
            "bold" => {
                let b = v.as_bool().ok_or("field.bold must be a boolean")?;
                ensure_obj(&mut text_obj["attributes"]).insert("bold".into(), json!(b));
            }
            "italic" => {
                let b = v.as_bool().ok_or("field.italic must be a boolean")?;
                ensure_obj(&mut text_obj["attributes"]).insert("italic".into(), json!(b));
            }
            "show_name" | "layer" | "raw" => {
                // Handled on the outer SchematicField / BoardField wrapper.
            }
            other => {
                return Err(format!(
                    "field has no settable `{other}` (valid: at, by, to, rot, visible, justify, halign, valign, text, size, bold, italic, show_name, layer, raw)"
                ));
            }
        }
    }
    Ok(())
}

fn sch_field_row(sym_ref: &str, field_name: &str, f: &Value, sheet: &str) -> Value {
    let t = &f["text"];
    let a = &t["attributes"];
    // In proto3 KiCad omits `SchematicField.visible` when false while leaving `text.attributes.visible` true.
    let vis = f["visible"].as_bool().unwrap_or(false);
    let mut r = json!({
        "ref": sym_ref,
        "field": field_name,
        "text": t["text"].as_str().unwrap_or(""),
        "at": xy(&t["position"]),
        "rot": a["angle"]["value_degrees"].as_f64().unwrap_or(0.0),
        "visible": vis,
    });
    if let Some(j) = justify_row(a) {
        r["justify"] = j;
    }
    if a["size"].is_object() {
        r["size"] = xy(&a["size"]);
    }
    if !sheet.is_empty() && sheet != "/" {
        r["sheet"] = json!(sheet);
    }
    r
}

fn board_field_row(fp_ref: &str, field_name: &str, f: &Value) -> Value {
    let bt = &f["text"];
    let t = &bt["text"];
    let a = &t["attributes"];
    let vis = f["visible"]
        .as_bool()
        .or_else(|| a["visible"].as_bool())
        .unwrap_or(true);
    let mut r = json!({
        "ref": fp_ref,
        "field": field_name,
        "text": t["text"].as_str().unwrap_or(""),
        "at": xy(&t["position"]),
        "rot": a["angle"]["value_degrees"].as_f64().unwrap_or(0.0),
        "visible": vis,
    });
    if let Some(layer) = bt["layer"].as_str() {
        r["layer"] = json!(layer_name(layer));
    }
    if let Some(j) = justify_row(a) {
        r["justify"] = j;
    }
    if a["size"].is_object() {
        r["size"] = xy(&a["size"]);
    }
    r
}

fn apply_sch_field_wrapper(
    f: &mut Value,
    fallback_pos: &Value,
    with: &Map<String, Value>,
    by: Option<(f64, f64)>,
) -> Result<(bool, Option<String>), String> {
    if with.contains_key("layer") {
        return Err("schematic symbol fields do not have a PCB layer".into());
    }
    let mut set_visible = None;
    let mut set_text = None;
    let mut moved = false;
    if !f["text"].is_object() {
        f["text"] = json!({"position": fallback_pos.clone(), "attributes": {"size": {"x_nm": "1270000", "y_nm": "1270000"}}});
    }
    apply_common_text_attrs(
        &mut f["text"],
        fallback_pos,
        with,
        by,
        &mut set_visible,
        &mut set_text,
        &mut moved,
    )?;
    if moved {
        f["allow_auto_place"] = json!(false);
    }
    if let Some(b) = set_visible {
        f["visible"] = json!(b);
    }
    if let Some(sn) = with.get("show_name") {
        let b = sn.as_bool().ok_or("field.show_name must be a boolean")?;
        f["show_name"] = json!(b);
    }
    if let Some(raw_patch) = with.get("raw") {
        merge(f, raw_patch);
    }
    Ok((moved, set_text))
}

fn apply_board_field_wrapper(
    f: &mut Value,
    fallback_pos: &Value,
    with: &Map<String, Value>,
    by: Option<(f64, f64)>,
) -> Result<(), String> {
    if with.contains_key("show_name") {
        return Err("board footprint fields do not have show_name".into());
    }
    let mut set_visible = None;
    let mut set_text = None;
    let mut moved = false;
    if !f["text"].is_object() {
        f["text"] = json!({"text": {"position": fallback_pos.clone(), "attributes": {"size": {"x_nm": "1000000", "y_nm": "1000000"}}}});
    }
    if !f["text"]["text"].is_object() {
        f["text"]["text"] = json!({"position": fallback_pos.clone(), "attributes": {"size": {"x_nm": "1000000", "y_nm": "1000000"}}});
    }
    apply_common_text_attrs(
        &mut f["text"]["text"],
        fallback_pos,
        with,
        by,
        &mut set_visible,
        &mut set_text,
        &mut moved,
    )?;
    if moved {
        f["allow_auto_place"] = json!(false);
    }
    if let Some(b) = set_visible {
        f["visible"] = json!(b);
    }
    if let Some(layer) = with.get("layer") {
        let s = layer.as_str().ok_or("field.layer must be text")?;
        f["text"]["layer"] = json!(layer_enum(s));
    }
    if let Some(raw_patch) = with.get("raw") {
        merge(f, raw_patch);
    }
    Ok(())
}

/// Apply an addressable [`FieldOp`] to one raw `SchematicSymbolInstance` (`"symbol"`)
/// or `FootprintInstance` (`"footprint"`).
pub fn apply_field_op(kind: &str, raw: &mut Value, op: &FieldOp) -> Result<FieldApplyResult, String> {
    let mut body = false;
    let mut rows = Vec::new();
    let mut expect = Vec::new();

    match kind {
        "symbol" => {
            let sym_ref = text2(&raw["reference_field"]).to_string();
            let sym_pos = raw["position"].clone();
            let sheet = raw["path"]["path_human_readable"]
                .as_str()
                .unwrap_or("/")
                .to_string();
            let mut any_moved = false;

            for requested in &op.field_names {
                if let Some((slot, canon_name)) = canonical_builtin_field(requested) {
                    if !raw[slot].is_object() {
                        let mut f = sch_field(canon_name, "", raw);
                        let default_vis = matches!(slot, "reference_field" | "value_field");
                        f["visible"] = json!(default_vis);
                        f["text"]["attributes"]["visible"] = json!(default_vis);
                        raw[slot] = f;
                    }
                    let (moved, set_text) =
                        apply_sch_field_wrapper(&mut raw[slot], &sym_pos, &op.with, op.by)?;
                    any_moved |= moved;
                    if let Some(t) = set_text {
                        let effective_ref = if slot == "reference_field" {
                            t.clone()
                        } else {
                            sym_ref.clone()
                        };
                        expect.push((effective_ref, canon_name.to_string(), t));
                    }
                    let cur_ref = text2(&raw["reference_field"]).to_string();
                    rows.push(sch_field_row(&cur_ref, canon_name, &raw[slot], &sheet));
                } else {
                    let has_text = op.with.contains_key("text") || op.with.contains_key("value");
                    let found_idx = raw["user_fields"].as_array().and_then(|fs| {
                        fs.iter()
                            .position(|f| f["name"].as_str() == Some(requested.as_str()))
                            .or_else(|| {
                                fs.iter().position(|f| {
                                    f["name"]
                                        .as_str()
                                        .is_some_and(|n| n.eq_ignore_ascii_case(requested))
                                })
                            })
                    });

                    let idx = match found_idx {
                        Some(i) => i,
                        None if has_text => {
                            let new_f = sch_field(requested, "", raw);
                            if !raw["user_fields"].is_array() {
                                raw["user_fields"] = json!([]);
                            }
                            let fs = raw["user_fields"].as_array_mut().unwrap();
                            fs.push(new_f);
                            fs.len() - 1
                        }
                        None => {
                            let mut avail = vec![
                                "Reference".to_string(),
                                "Value".to_string(),
                                "Footprint".to_string(),
                                "Datasheet".to_string(),
                                "Description".to_string(),
                            ];
                            for f in raw["user_fields"].as_array().into_iter().flatten() {
                                if let Some(n) = f["name"].as_str().filter(|n| !n.is_empty()) {
                                    avail.push(n.to_string());
                                }
                            }
                            return Err(format!(
                                "symbol `{sym_ref}` has no field `{requested}` (available: {})",
                                avail.join(", ")
                            ));
                        }
                    };

                    let field_slot = &mut raw["user_fields"][idx];
                    let actual_name = field_slot["name"]
                        .as_str()
                        .unwrap_or(requested)
                        .to_string();
                    let (moved, set_text) =
                        apply_sch_field_wrapper(field_slot, &sym_pos, &op.with, op.by)?;
                    any_moved |= moved;
                    if let Some(t) = set_text {
                        expect.push((sym_ref.clone(), actual_name.clone(), t));
                    }
                    rows.push(sch_field_row(
                        &sym_ref,
                        &actual_name,
                        &raw["user_fields"][idx],
                        &sheet,
                    ));
                }
            }
            if any_moved {
                raw["fields_autoplaced"] = json!(false);
            }
        }
        "footprint" => {
            let fp_ref = text3(&raw["reference_field"]).to_string();
            let fp_pos = raw["position"].clone();

            for requested in &op.field_names {
                let builtin = match requested.trim().to_ascii_lowercase().as_str() {
                    "reference" | "ref" => Some(("reference_field", "Reference")),
                    "value" => Some(("value_field", "Value")),
                    "datasheet" => Some(("datasheet_field", "Datasheet")),
                    "description" => Some(("description_field", "Description")),
                    _ => None,
                };
                if let Some((slot, canon_name)) = builtin {
                    if !raw[slot].is_object() {
                        raw[slot] = board_field(canon_name, "", raw);
                    }
                    apply_board_field_wrapper(&mut raw[slot], &fp_pos, &op.with, op.by)?;
                    let cur_ref = text3(&raw["reference_field"]).to_string();
                    rows.push(board_field_row(&cur_ref, canon_name, &raw[slot]));
                } else {
                    body = true;
                    let has_text = op.with.contains_key("text") || op.with.contains_key("value");
                    let items = raw["definition"]["items"]
                        .as_array()
                        .ok_or("the footprint has no body")?;
                    let found_idx = items
                        .iter()
                        .position(|i| {
                            i["@type"].as_str().is_some_and(|t| t.ends_with(".Field"))
                                && i["name"].as_str() == Some(requested.as_str())
                        })
                        .or_else(|| {
                            items.iter().position(|i| {
                                i["@type"].as_str().is_some_and(|t| t.ends_with(".Field"))
                                    && i["name"]
                                        .as_str()
                                        .is_some_and(|n| n.eq_ignore_ascii_case(requested))
                            })
                        });

                    let idx = match found_idx {
                        Some(i) => i,
                        None if has_text => {
                            let new_f = board_field(requested, "", raw);
                            let items_mut = raw["definition"]["items"].as_array_mut().unwrap();
                            items_mut.push(new_f);
                            items_mut.len() - 1
                        }
                        None => {
                            let mut avail = vec![
                                "Reference".to_string(),
                                "Value".to_string(),
                                "Datasheet".to_string(),
                                "Description".to_string(),
                            ];
                            for i in items
                                .iter()
                                .filter(|i| i["@type"].as_str().is_some_and(|t| t.ends_with(".Field")))
                            {
                                if let Some(n) = i["name"].as_str().filter(|n| !n.is_empty()) {
                                    avail.push(n.to_string());
                                }
                            }
                            return Err(format!(
                                "footprint `{fp_ref}` has no field `{requested}` (available: {})",
                                avail.join(", ")
                            ));
                        }
                    };

                    let field_slot = &mut raw["definition"]["items"][idx];
                    let actual_name = field_slot["name"]
                        .as_str()
                        .unwrap_or(requested)
                        .to_string();
                    apply_board_field_wrapper(field_slot, &fp_pos, &op.with, op.by)?;
                    rows.push(board_field_row(
                        &fp_ref,
                        &actual_name,
                        &raw["definition"]["items"][idx],
                    ));
                }
            }
        }
        other => return Err(format!("field targeting is not supported on `{other}`")),
    }

    Ok(FieldApplyResult { body, rows, expect })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fp_with_pads() -> Value {
        json!({
            "@type": format!("{BT}FootprintInstance"),
            "id": {"value": "fp-q1"},
            "position": {"x_nm": "100000000", "y_nm": "50000000"},
            "orientation": {"value_degrees": 0.0},
            "layer": "BL_F_Cu",
            "reference_field": {"name": "Reference", "text": {"layer": "BL_F_SilkS", "text": {"text": "Q1", "position": {"x_nm": "100000000", "y_nm": "48000000"}}}},
            "value_field": {"name": "Value", "text": {"layer": "BL_F_Fab", "text": {"text": "MOSFET", "position": {"x_nm": "100000000", "y_nm": "52000000"}}}},
            "definition": {
                "items": [
                    {
                        "@type": format!("{BT}Pad"),
                        "id": {"value": "pad-q1-1"},
                        "number": "1",
                        "type": "PT_SMD",
                        "net": {"name": "GND", "code": 1},
                        "position": {"x_nm": "99000000", "y_nm": "50000000"},
                        "pad_stack": {
                            "type": "PST_NORMAL",
                            "layers": ["BL_F_Cu", "BL_F_Mask", "BL_F_Paste"],
                            "copper_layers": [
                                {"layer": "BL_F_Cu", "shape": "PSS_RECTANGLE", "size": {"x_nm": "600000", "y_nm": "1000000"}}
                            ],
                            "front_outer_layers": {
                                "solder_mask_mode": "SMM_FROM_DESIGN_RULES",
                                "solder_paste_mode": "SPM_FROM_DESIGN_RULES"
                            }
                        }
                    },
                    {
                        "@type": format!("{BT}Pad"),
                        "id": {"value": "pad-q1-4"},
                        "number": "4",
                        "type": "PT_SMD",
                        "net": {"name": "/GATE", "code": 4},
                        "position": {"x_nm": "101000000", "y_nm": "50000000"},
                        "pad_stack": {
                            "type": "PST_NORMAL",
                            "layers": ["BL_F_Cu", "BL_F_Mask", "BL_F_Paste"],
                            "copper_layers": [
                                {"layer": "BL_F_Cu", "shape": "PSS_ROUNDRECT", "size": {"x_nm": "500000", "y_nm": "900000"}, "corner_rounding_ratio": 0.25}
                            ]
                        }
                    }
                ]
            }
        })
    }

    fn sample_pth_fp() -> Value {
        json!({
            "@type": format!("{BT}FootprintInstance"),
            "id": {"value": "fp-e13"},
            "position": {"x_nm": "20000000", "y_nm": "20000000"},
            "layer": "BL_F_Cu",
            "reference_field": {"name": "Reference", "text": {"text": {"text": "E13"}}},
            "value_field": {"name": "Value", "text": {"text": {"text": "Electrode"}}},
            "definition": {
                "items": [
                    {
                        "@type": format!("{BT}Pad"),
                        "id": {"value": "pad-e13-1"},
                        "number": "1",
                        "type": "PT_PTH",
                        "net": {"name": "/CH1"},
                        "position": {"x_nm": "20000000", "y_nm": "20000000"},
                        "pad_stack": {
                            "type": "PST_NORMAL",
                            "layers": ["BL_F_Cu", "BL_B_Cu", "BL_F_Mask", "BL_B_Mask"],
                            "copper_layers": [
                                {"layer": "BL_F_Cu", "shape": "PSS_CIRCLE", "size": {"x_nm": "2000000", "y_nm": "2000000"}}
                            ]
                        }
                    },
                    {
                        "@type": format!("{BT}Pad"),
                        "id": {"value": "pad-e13-2"},
                        "number": "2",
                        "type": "PT_PTH",
                        "net": {"name": "/CH2"},
                        "position": {"x_nm": "25000000", "y_nm": "20000000"},
                        "pad_stack": {
                            "type": "PST_NORMAL",
                            "layers": ["BL_F_Cu", "BL_B_Cu", "BL_F_Mask", "BL_B_Mask"],
                            "copper_layers": [
                                {"layer": "BL_F_Cu", "shape": "PSS_CIRCLE", "size": {"x_nm": "2000000", "y_nm": "2000000"}}
                            ]
                        }
                    }
                ]
            }
        })
    }

    fn sample_symbol() -> Value {
        json!({
            "@type": format!("{ST}SchematicSymbolInstance"),
            "id": {"value": "sym-c5"},
            "path": {"path": [{"value": "root"}], "path_human_readable": "/"},
            "position": {"x_nm": "100000000", "y_nm": "50000000"},
            "transform": {"orientation": "SSO_0"},
            "unit": {"unit": 1},
            "fields_autoplaced": true,
            "reference_field": {
                "name": "Reference",
                "visible": true,
                "text": {
                    "text": "C5",
                    "position": {"x_nm": "102540000", "y_nm": "48730000"},
                    "attributes": {"visible": true, "size": {"x_nm": "1270000", "y_nm": "1270000"}}
                }
            },
            "value_field": {
                "name": "Value",
                "visible": true,
                "text": {
                    "text": "100nF",
                    "position": {"x_nm": "102540000", "y_nm": "51270000"},
                    "attributes": {"visible": true, "size": {"x_nm": "1270000", "y_nm": "1270000"}}
                }
            },
            "footprint_field": {
                "name": "Footprint",
                "visible": false,
                "text": {
                    "text": "Capacitor_SMD:C_0402",
                    "position": {"x_nm": "100000000", "y_nm": "50000000"},
                    "attributes": {"visible": false, "size": {"x_nm": "1270000", "y_nm": "1270000"}}
                }
            },
            "user_fields": [
                {
                    "name": "MPN",
                    "visible": false,
                    "text": {
                        "text": "CL05B104KO5NNNC",
                        "position": {"x_nm": "100000000", "y_nm": "50000000"},
                        "attributes": {"visible": false, "size": {"x_nm": "1270000", "y_nm": "1270000"}}
                    }
                }
            ]
        })
    }

    #[test]
    fn pad_shorthand_and_selectors_avoid_cross_product() {
        assert_eq!(parse_pad_shorthand("U1.4"), Some(("U1", "4")));
        assert_eq!(parse_pad_shorthand("Q1.4"), Some(("Q1", "4")));
        assert_eq!(parse_pad_shorthand("R1"), None);
        assert_eq!(parse_pad_shorthand(".4"), None);
        assert_eq!(parse_pad_shorthand("U1."), None);

        assert_eq!(
            pad_selector(&json!("Q1.4"), true).unwrap(),
            Some(json!({"kind": "pad", "ref": "Q1", "pad": "4"}))
        );
        assert_eq!(pad_selector(&json!("Q1.4"), false).unwrap(), None);
        assert_eq!(
            pad_selector(&json!({"ref": "Q1", "pad": "4"}), true).unwrap(),
            Some(json!({"kind": "pad", "ref": "Q1", "pad": "4"}))
        );
        // Mixed pad & footprint list fails explicitly.
        assert!(pad_selector(&json!(["Q1.4", "R1"]), true).is_err());

        // Heterogeneous pairs ["Q1.4", "E13.1"] match ONLY Q1.4 and E13.1 (not Q1.1 or E13.4).
        let sel = pad_selector(&json!(["Q1.4", "E13.1"]), true)
            .unwrap()
            .unwrap();
        assert!(pad_matches(&sel, &json!({"ref": "Q1", "pad": "4"})));
        assert!(pad_matches(&sel, &json!({"ref": "E13", "pad": "1"})));
        assert!(!pad_matches(&sel, &json!({"ref": "Q1", "pad": "1"})));
        assert!(!pad_matches(&sel, &json!({"ref": "E13", "pad": "4"})));
    }

    #[test]
    fn pad_set_mutates_size_shape_teardrop_margins_net_on_owning_footprint() {
        let fps = vec![(sample_fp_with_pads(), Value::Null)];
        let sel = pad_selector(&json!("Q1.4"), true).unwrap().unwrap();
        let (mod_fps, rows) = apply_pads_on_footprints(
            fps,
            &sel,
            &json!({
                "size": [0.4, 0.75],
                "shape": "roundrect",
                "roundrect_ratio": 0.2,
                "teardrop": {
                    "enabled": true,
                    "curved_edges": true,
                    "max_length": 1.2,
                    "best_length_ratio": 0.5
                },
                "mask_margin": 0.05,
                "paste_margin": -0.02,
                "paste_margin_ratio": -0.1,
                "net": "/GATE_DRV"
            }),
        )
        .unwrap();

        assert_eq!(mod_fps.len(), 1);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["ref"], "Q1");
        assert_eq!(rows[0]["pad"], "4");
        assert_eq!(rows[0]["size"], json!([0.4, 0.75]));
        assert_eq!(rows[0]["shape"], "roundrect");
        assert_eq!(rows[0]["teardrop"], true);
        assert_eq!(rows[0]["mask_margin"], 0.05);
        assert_eq!(rows[0]["paste_margin"], -0.02);
        assert_eq!(rows[0]["net"], "/GATE_DRV");

        let pad4 = &mod_fps[0].0["definition"]["items"][1];
        assert_eq!(
            pad4["pad_stack"]["copper_layers"][0]["size"],
            json!({"x_nm": "400000", "y_nm": "750000"})
        );
        assert_eq!(
            pad4["pad_stack"]["copper_layers"][0]["shape"],
            "PSS_ROUNDRECT"
        );
        assert_eq!(
            pad4["pad_stack"]["copper_layers"][0]["corner_rounding_ratio"],
            0.2
        );
        assert_eq!(pad4["teardrop"]["mode"], "PTM_ENABLED");
        assert_eq!(pad4["teardrop"]["curved_edges"], true);
        assert_eq!(pad4["teardrop"]["max_length"]["value_nm"], "1200000");
        assert_eq!(
            pad4["pad_stack"]["front_outer_layers"]["solder_mask_settings"]["solder_mask_margin"]
                ["value_nm"],
            "50000"
        );
        assert_eq!(
            pad4["pad_stack"]["front_outer_layers"]["solder_paste_settings"]["solder_paste_margin"]
                ["value_nm"],
            "-20000"
        );
        assert_eq!(
            pad4["pad_stack"]["front_outer_layers"]["solder_paste_settings"]
                ["solder_paste_margin_ratio"]["value"],
            -0.1
        );
        assert_eq!(pad4["net"], json!({"name": "/GATE_DRV"}));
        // Pad 1 on Q1 must remain completely untouched.
        assert_eq!(mod_fps[0].0["definition"]["items"][0]["net"]["name"], "GND");
    }

    #[test]
    fn pad_set_by_footprint_ref_batches_all_pads_into_single_footprint_update_and_pth_updates_both_outer_layers()
    {
        let fps = vec![(sample_pth_fp(), Value::Null)];
        let sel = pad_selector(&json!({"kind": "pad", "ref": "E13"}), true)
            .unwrap()
            .unwrap();
        let (mod_fps, rows) = apply_pads_on_footprints(
            fps,
            &sel,
            &json!({"teardrop": true, "mask_margin": 0.08}),
        )
        .unwrap();

        assert_eq!(
            mod_fps.len(),
            1,
            "multiple pads on E13 must produce a single FootprintInstance update"
        );
        assert_eq!(rows.len(), 2);
        for i in 0..2 {
            let p = &mod_fps[0].0["definition"]["items"][i];
            assert_eq!(p["teardrop"]["mode"], "PTM_ENABLED");
            assert_eq!(
                p["pad_stack"]["front_outer_layers"]["solder_mask_settings"]["solder_mask_margin"]
                    ["value_nm"],
                "80000"
            );
            assert_eq!(
                p["pad_stack"]["back_outer_layers"]["solder_mask_settings"]["solder_mask_margin"]
                    ["value_nm"],
                "80000"
            );
        }

        // Pad UUID selector works too (ZK_USB_Crypto_Miner case).
        let fps2 = vec![(sample_fp_with_pads(), Value::Null)];
        let sel_id = pad_selector(&json!({"kind": "pad", "id": "pad-q1-4"}), true)
            .unwrap()
            .unwrap();
        let (mod_fps2, rows2) =
            apply_pads_on_footprints(fps2, &sel_id, &json!({"size": 0.6, "shape": "circle"}))
                .unwrap();
        assert_eq!(mod_fps2.len(), 1);
        assert_eq!(rows2[0]["pad"], "4");
        assert_eq!(rows2[0]["size"], json!([0.6, 0.6]));
        assert_eq!(rows2[0]["shape"], "circle");

        // Explicit missing pad in pair list errors clearly.
        let fps3 = vec![(sample_fp_with_pads(), Value::Null)];
        let sel_bad = pad_selector(&json!(["Q1.4", "Q1.99"]), true)
            .unwrap()
            .unwrap();
        assert!(apply_pads_on_footprints(fps3, &sel_bad, &json!({"size": 0.5}))
            .unwrap_err()
            .contains("no pad `Q1.99`"));
    }

    #[test]
    fn symbol_and_footprint_attributes_map_with_correct_polarity() {
        let mut sym = sample_symbol();
        assert_eq!(
            apply_item_attr("symbol", &mut sym, "dnp", &json!(true)),
            Ok(true)
        );
        assert_eq!(
            apply_item_attr("symbol", &mut sym, "in_bom", &json!(false)),
            Ok(true)
        );
        assert_eq!(
            apply_item_attr("symbol", &mut sym, "on_board", &json!(false)),
            Ok(true)
        );
        assert_eq!(
            apply_item_attr("symbol", &mut sym, "in_pos", &json!(false)),
            Ok(true)
        );
        assert_eq!(
            apply_item_attr("symbol", &mut sym, "in_sim", &json!(false)),
            Ok(true)
        );

        assert_eq!(
            sym["attributes"],
            json!({
                "do_not_populate": true,
                "exclude_from_bill_of_materials": true,
                "exclude_from_board": true,
                "exclude_from_position_files": true,
                "exclude_from_simulation": true,
            })
        );

        let mut sym_row = json!({"ref": "C5", "lib": "Device:C", "sheet": "/"});
        enrich_item_attrs("symbol", &sym, &mut sym_row);
        assert_eq!(sym_row["dnp"], true);
        assert_eq!(sym_row["in_bom"], false);
        assert_eq!(sym_row["on_board"], false);
        assert_eq!(sym_row["in_pos"], false);
        assert_eq!(sym_row["in_sim"], false);

        // Clearing flags back to defaults.
        for (k, v) in [
            ("dnp", false),
            ("in_bom", true),
            ("on_board", true),
            ("in_pos", true),
            ("in_sim", true),
        ] {
            assert_eq!(apply_item_attr("symbol", &mut sym, k, &json!(v)), Ok(true));
        }
        assert_eq!(
            sym["attributes"],
            json!({
                "do_not_populate": false,
                "exclude_from_bill_of_materials": false,
                "exclude_from_board": false,
                "exclude_from_position_files": false,
                "exclude_from_simulation": false,
            })
        );

        let mut clean_row = json!({"ref": "C5", "lib": "Device:C", "sheet": "/"});
        enrich_item_attrs("symbol", &sym, &mut clean_row);
        assert!(clean_row.get("dnp").is_none());
        assert_eq!(default_attr_value(&clean_row, "dnp"), Some(false));
        assert_eq!(default_attr_value(&clean_row, "in_bom"), Some(true));
        assert_eq!(default_attr_value(&clean_row, "on_board"), Some(true));

        // Strict bool check and footprint on_board refusal.
        assert!(apply_item_attr("symbol", &mut sym, "dnp", &json!("yes")).is_err());
        let mut fp = sample_fp_with_pads();
        assert_eq!(
            apply_item_attr("footprint", &mut fp, "dnp", &json!(true)),
            Ok(true)
        );
        assert_eq!(
            apply_item_attr("footprint", &mut fp, "in_bom", &json!(false)),
            Ok(true)
        );
        assert!(apply_item_attr("footprint", &mut fp, "on_board", &json!(false)).is_err());
    }

    #[test]
    fn addressable_schematic_field_placement_handles_all_call_forms_and_custom_fields() {
        // Form 1: standard set selector + top-level keys
        let fop1 = extract_field_op(
            "set",
            &json!({"set": {"ref": "C5", "field": "Value"}, "at": [105.0, 52.5], "rot": 90, "visible": true, "justify": "left top"}),
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(fop1.parent_sel, json!({"kind": "symbol", "ref": "C5"}));
        assert_eq!(fop1.field_names, vec!["Value"]);

        let mut sym = sample_symbol();
        let res = apply_field_op("symbol", &mut sym, &fop1).unwrap();
        assert!(!res.body);
        assert_eq!(sym["fields_autoplaced"], false);
        assert_eq!(
            sym["value_field"]["text"]["position"],
            json!({"x_nm": "105000000", "y_nm": "52500000"})
        );
        assert_eq!(
            sym["value_field"]["text"]["attributes"]["angle"]["value_degrees"],
            90.0
        );
        assert_eq!(sym["value_field"]["visible"], true);
        assert_eq!(sym["value_field"]["text"]["attributes"]["visible"], true);
        assert_eq!(
            sym["value_field"]["text"]["attributes"]["horizontal_alignment"],
            "HA_LEFT"
        );
        assert_eq!(
            sym["value_field"]["text"]["attributes"]["vertical_alignment"],
            "VA_TOP"
        );
        assert_eq!(res.rows[0]["at"], json!([105.0, 52.5]));
        assert_eq!(res.rows[0]["rot"], 90.0);
        assert_eq!(res.rows[0]["visible"], true);
        assert_eq!(res.rows[0]["justify"], json!(["left", "top"]));

        // Form 2: inline spec syntax `set {ref: "C5", field: "Value", at: ..., rot: ..., visible: ..., justify: ...}`
        let fop2 = extract_field_op(
            "set",
            &json!({"set": {"ref": "C5", "field": "Footprint", "at": [100.0, 55.0], "rot": 0, "visible": false, "justify": "right"}}),
            false,
        )
        .unwrap()
        .unwrap();
        let res2 = apply_field_op("symbol", &mut sym, &fop2).unwrap();
        assert_eq!(sym["footprint_field"]["visible"], false);
        assert_eq!(sym["footprint_field"]["text"]["attributes"]["visible"], false);
        assert_eq!(
            sym["footprint_field"]["text"]["attributes"]["horizontal_alignment"],
            "HA_RIGHT"
        );
        assert_eq!(res2.rows[0]["justify"], json!("right"));

        // Form 3: move by relative offset (Avizo Health evidence)
        let fop3 = extract_field_op(
            "move",
            &json!({"move": {"ref": "C5", "field": "Value"}, "by": [0.0, -2.5]}),
            false,
        )
        .unwrap()
        .unwrap();
        let res3 = apply_field_op("symbol", &mut sym, &fop3).unwrap();
        assert_eq!(res3.rows[0]["at"], json!([105.0, 50.0]));

        // Form 4: top-level `field` key + custom user field `MPN`
        let fop4 = extract_field_op(
            "set",
            &json!({"set": "C5", "field": "MPN", "at": [106.0, 56.0], "visible": true, "justify": ["center", "bottom"], "size": 1.0, "bold": true}),
            false,
        )
        .unwrap()
        .unwrap();
        let res4 = apply_field_op("symbol", &mut sym, &fop4).unwrap();
        assert_eq!(res4.rows[0]["field"], "MPN");
        assert_eq!(res4.rows[0]["visible"], true);
        assert_eq!(res4.rows[0]["justify"], json!(["center", "bottom"]));
        assert_eq!(sym["user_fields"][0]["visible"], true);
        assert_eq!(sym["user_fields"][0]["text"]["attributes"]["bold"], true);
        assert_eq!(
            sym["user_fields"][0]["text"]["attributes"]["size"],
            json!({"x_nm": "1000000", "y_nm": "1000000"})
        );

        // Missing custom field without text errors cleanly with available fields list.
        let fop_missing = extract_field_op(
            "set",
            &json!({"set": {"ref": "C5", "field": "NoSuchField"}, "visible": true}),
            false,
        )
        .unwrap()
        .unwrap();
        let err = apply_field_op("symbol", &mut sym, &fop_missing).unwrap_err();
        assert!(err.contains("no field `NoSuchField`") && err.contains("MPN"), "{err}");

        // Missing custom field WITH text creates it and applies placement.
        let fop_create = extract_field_op(
            "set",
            &json!({"set": {"ref": "C5", "field": "Tol"}, "text": "1%", "at": [108.0, 52.0], "visible": true}),
            false,
        )
        .unwrap()
        .unwrap();
        let res_create = apply_field_op("symbol", &mut sym, &fop_create).unwrap();
        assert_eq!(res_create.expect, vec![("C5".into(), "Tol".into(), "1%".into())]);
        assert_eq!(sym["user_fields"].as_array().unwrap().len(), 2);

        // Selector filter `value: "100nF"` stays in `parent_sel` when top-level mutation keys exist.
        let fop_filter = extract_field_op(
            "set",
            &json!({"set": {"value": "100nF", "field": "Value"}, "visible": false}),
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            fop_filter.parent_sel,
            json!({"kind": "symbol", "value": "100nF"})
        );
        assert!(!fop_filter.with.contains_key("value"));

        // Board footprint field placement (built-in + custom field sets `body = true`).
        let mut fp = sample_fp_with_pads();
        let fop_fp = extract_field_op(
            "set",
            &json!({"set": {"ref": "Q1", "field": "Reference"}, "at": [100.0, 47.0], "rot": 90, "visible": false, "layer": "F.Fab"}),
            true,
        )
        .unwrap()
        .unwrap();
        let res_fp = apply_field_op("footprint", &mut fp, &fop_fp).unwrap();
        assert!(!res_fp.body);
        assert_eq!(fp["reference_field"]["visible"], false);
        assert_eq!(fp["reference_field"]["text"]["layer"], "BL_F_Fab");
        assert_eq!(res_fp.rows[0]["layer"], "F.Fab");
        assert_eq!(res_fp.rows[0]["at"], json!([100.0, 47.0]));

        let fop_fp_custom = extract_field_op(
            "set",
            &json!({"set": "Q1", "field": "MPN", "text": "BSS138", "visible": false}),
            true,
        )
        .unwrap()
        .unwrap();
        let res_fp_custom = apply_field_op("footprint", &mut fp, &fop_fp_custom).unwrap();
        assert!(res_fp_custom.body, "custom board field must mark body = true");
        assert_eq!(res_fp_custom.rows[0]["text"], "BSS138");

        // `pad_touched_refs` returns None on wildcards and deduplicated refs on explicit pairs.
        assert_eq!(
            pad_touched_refs(&json!({"pairs": [["Q1", "1"], ["Q1", "4"], ["U2", "3"]]})),
            Some(vec!["Q1".into(), "U2".into()])
        );
        assert_eq!(pad_touched_refs(&json!({"pairs": [["Q*", "1"]]})), None);
    }

    #[test]
    fn generated_payloads_encode_cleanly_against_real_kicad_api_desc() {
        let desc_path = std::env::var("BACKPLANE_API_DESC")
            .ok()
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| {
                std::env::var("BACKPLANE_KICAD_CLI")
                    .ok()
                    .and_then(|c| {
                        std::path::Path::new(&c)
                            .parent()
                            .and_then(|b| b.parent())
                            .map(|r| r.join("share/backplane/api.desc"))
                    })
                    .filter(|p| p.is_file())
            });
        let Some(desc_path) = desc_path else {
            return;
        };
        let schema = crate::files::kicad::proto::load(&desc_path.to_string_lossy());
        let pad_md = schema
            .message("kiapi.board.types.Pad")
            .expect("explicit api.desc must define kiapi.board.types.Pad");
        let sym_md = schema
            .message("kiapi.schematic.types.SchematicSymbolInstance")
            .expect("explicit api.desc must define kiapi.schematic.types.SchematicSymbolInstance");

        // 1. Mutated Pad inside FootprintInstance
        let fps = vec![(sample_fp_with_pads(), Value::Null)];
        let sel = pad_selector(&json!("Q1.4"), true).unwrap().unwrap();
        let (mod_fps, _) = apply_pads_on_footprints(
            fps,
            &sel,
            &json!({
                "size": [0.4, 0.75],
                "shape": "roundrect",
                "roundrect_ratio": 0.2,
                "teardrop": {"enabled": true, "curved_edges": true, "max_length": 1.2},
                "mask_margin": 0.05,
                "paste_margin": -0.02,
                "net": "/GATE_DRV"
            }),
        )
        .unwrap();
        let mut pad4 = mod_fps[0].0["definition"]["items"][1].clone();
        pad4.as_object_mut().unwrap().remove("@type");
        let pad_bytes = crate::files::kicad::proto::encode_message(&pad_md, &pad4)
            .expect("mutated Pad must encode cleanly against KiCad api.desc");
        assert!(!pad_bytes.is_empty());

        // 2. Mutated SchematicSymbolInstance (attributes + field placement)
        let mut sym = sample_symbol();
        for (k, v) in [
            ("dnp", true),
            ("in_bom", false),
            ("on_board", false),
            ("in_pos", false),
            ("in_sim", false),
        ] {
            apply_item_attr("symbol", &mut sym, k, &json!(v)).unwrap();
        }
        let fop = extract_field_op(
            "set",
            &json!({"set": {"ref": "C5", "field": "Value"}, "at": [105.0, 52.5], "rot": 90, "visible": true, "justify": "left top", "size": [1.5, 1.5], "bold": true}),
            false,
        )
        .unwrap()
        .unwrap();
        apply_field_op("symbol", &mut sym, &fop).unwrap();
        sym.as_object_mut().unwrap().remove("@type");
        let sym_bytes = crate::files::kicad::proto::encode_message(&sym_md, &sym)
            .expect("mutated SchematicSymbolInstance must encode cleanly against KiCad api.desc");
        assert!(!sym_bytes.is_empty());
    }

    #[tokio::test]
    async fn kedit_run_end_to_end_pad_set_readback_symbol_attrs_and_field_placement() {
        use std::sync::Mutex;

        struct MockKiCad {
            fps: Mutex<Vec<Value>>,
            syms: Mutex<Vec<Value>>,
            drop_mask_margin: bool,
            log: Mutex<Vec<(String, Value)>>,
        }
        impl Call for MockKiCad {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    let short = ty.rsplit('.').next().unwrap_or("");
                    self.log.lock().unwrap().push((short.to_string(), msg.clone()));
                    Ok(match short {
                        "GetOpenDocuments" => json!({"documents": [{"type": msg["type"], "board_filename": "b.kicad_pcb", "project": {"name": "b", "path": "/p"}}]}),
                        "GetSchematicHierarchy" => json!({"top_level_sheets": [{"path": {"path": [{"value": "root"}], "path_human_readable": "/"}}]}),
                        "GetItems" => match msg["types"][0].as_str().unwrap_or("") {
                            "KOT_PCB_FOOTPRINT" => json!({"items": self.fps.lock().unwrap().clone()}),
                            "KOT_SCH_SYMBOL" => json!({"items": self.syms.lock().unwrap().clone()}),
                            _ => json!({"items": []}),
                        },
                        "BeginCommit" => json!({"id": {"value": "c1"}}),
                        "UpdateItems" => {
                            let mut out = Vec::new();
                            for raw in msg["items"].as_array().into_iter().flatten() {
                                let mut kept = raw.clone();
                                if self.drop_mask_margin {
                                    if let Some(items) = kept["definition"]["items"].as_array_mut() {
                                        for it in items {
                                            if let Some(front) = it["pad_stack"]["front_outer_layers"].as_object_mut() {
                                                front.remove("solder_mask_settings");
                                            }
                                        }
                                    }
                                }
                                let id = kept["id"].clone();
                                if kept["@type"].as_str().is_some_and(|t| t.ends_with(".FootprintInstance")) {
                                    for f in self.fps.lock().unwrap().iter_mut() {
                                        if f["id"] == id { *f = kept.clone(); }
                                    }
                                } else {
                                    for s in self.syms.lock().unwrap().iter_mut() {
                                        if s["id"] == id { *s = kept.clone(); }
                                    }
                                }
                                out.push(json!({"status": {"code": "ISC_OK"}, "item": kept}));
                            }
                            json!({"updated_items": out})
                        }
                        _ => json!({}),
                    })
                })
            }
        }

        // 1. Board pad `set` updates owning footprint body, triggers RefillZones, and reads back cleanly.
        let mock = MockKiCad {
            fps: Mutex::new(vec![sample_fp_with_pads()]),
            syms: Mutex::new(vec![]),
            drop_mask_margin: false,
            log: Mutex::new(vec![]),
        };
        let out = run(
            &mock,
            "/p/b.kicad_pcb",
            &json!({
                "ops": [
                    {"set": "Q1.4", "size": [0.45, 0.8], "shape": "rect", "teardrop": true, "mask_margin": 0.06, "paste_margin": -0.02, "net": "GND"},
                    {"find": "Q1.4"}
                ]
            }),
        )
        .await
        .unwrap();
        assert_eq!(out["saved"], "/p/b.kicad_pcb");
        assert!(out["results"][0].get("warnings").is_none(), "{out}");
        assert_eq!(out["results"][0]["updated"][0]["size"], json!([0.45, 0.8]));
        assert_eq!(out["results"][0]["updated"][0]["shape"], "rect");
        assert_eq!(out["results"][0]["updated"][0]["teardrop"], true);
        assert_eq!(out["results"][0]["updated"][0]["mask_margin"], 0.06);
        assert_eq!(out["results"][0]["updated"][0]["net"], "GND");
        assert_eq!(out["results"][1]["rows"][0]["net"], "GND");
        let calls: Vec<String> = mock.log.lock().unwrap().iter().map(|(c, _)| c.clone()).collect();
        assert!(calls.contains(&"RefillZones".to_string()), "{calls:?}");

        // 2. When KiCad silently drops a requested pad property, readback surfaces a warning.
        let mock_drop = MockKiCad {
            fps: Mutex::new(vec![sample_fp_with_pads()]),
            syms: Mutex::new(vec![]),
            drop_mask_margin: true,
            log: Mutex::new(vec![]),
        };
        let out_drop = run(
            &mock_drop,
            "/p/b.kicad_pcb",
            &json!({"ops": [{"set": "Q1.4", "mask_margin": 0.06}]}),
        )
        .await
        .unwrap();
        let warns = out_drop["results"][0]["warnings"].as_array().expect("expected readback warning");
        assert!(warns[0].as_str().unwrap().contains("mask_margin"), "{warns:?}");

        // 3. Schematic symbol attrs + inline field placement + chained relative `move` in one batch.
        let mock_sch = MockKiCad {
            fps: Mutex::new(vec![]),
            syms: Mutex::new(vec![sample_symbol()]),
            drop_mask_margin: false,
            log: Mutex::new(vec![]),
        };
        let out_sch = run(
            &mock_sch,
            "/p/b.kicad_sch",
            &json!({
                "ops": [
                    {"set": "C5", "dnp": true, "in_bom": false, "on_board": false, "in_pos": false, "in_sim": false},
                    {"set": {"ref": "C5", "field": "Value", "at": [105.0, 52.5], "rot": 90, "visible": false, "justify": "left top"}},
                    {"move": {"ref": "C5", "field": "Value"}, "by": [2.54, 0.0]},
                    {"find": {"kind": "symbol", "dnp": true, "in_bom": false, "on_board": false}}
                ]
            }),
        )
        .await
        .unwrap();
        assert_eq!(out_sch["saved"], "/p/b.kicad_sch");
        assert_eq!(out_sch["results"][0]["updated"][0]["dnp"], true);
        assert_eq!(out_sch["results"][0]["updated"][0]["in_bom"], false);
        assert_eq!(out_sch["results"][0]["updated"][0]["on_board"], false);
        assert_eq!(out_sch["results"][1]["updated"][0]["at"], json!([105.0, 52.5]));
        assert_eq!(out_sch["results"][1]["updated"][0]["justify"], json!(["left", "top"]));
        assert_eq!(out_sch["results"][2]["updated"][0]["at"], json!([107.54, 52.5]));
        assert_eq!(out_sch["results"][3]["rows"].as_array().unwrap().len(), 1);
        // Verify earlier `dnp: true` was NOT clobbered by the subsequent field ops!
        let final_sym = &mock_sch.syms.lock().unwrap()[0];
        assert_eq!(final_sym["attributes"]["do_not_populate"], true);
        assert_eq!(final_sym["attributes"]["exclude_from_bill_of_materials"], true);
        assert_eq!(final_sym["fields_autoplaced"], false);
        assert_eq!(final_sym["value_field"]["visible"], false);
    }

    #[test]
    fn pad_readback_indexes_by_kiid_for_duplicate_pad_numbers_and_flags_missing_or_deferred() {
        // Connector J1 has two shield tabs sharing pad number "SH" with distinct KIIDs.
        let j1 = json!({
            "@type": format!("{BT}FootprintInstance"),
            "id": {"value": "fp-j1"},
            "position": {"x_nm": "10000000", "y_nm": "10000000"},
            "layer": "BL_F_Cu",
            "reference_field": {"name": "Reference", "text": {"text": {"text": "J1"}}},
            "value_field": {"name": "Value", "text": {"text": {"text": "USB_C"}}},
            "definition": {
                "items": [
                    {
                        "@type": format!("{BT}Pad"),
                        "id": {"value": "pad-sh-a"},
                        "number": "SH",
                        "type": "PT_SMD",
                        "net": {"name": "GND"},
                        "position": {"x_nm": "8000000", "y_nm": "10000000"},
                        "pad_stack": {
                            "type": "PST_NORMAL",
                            "layers": ["BL_F_Cu"],
                            "copper_layers": [{"layer": "BL_F_Cu", "shape": "PSS_RECTANGLE", "size": {"x_nm": "1000000", "y_nm": "2000000"}}]
                        }
                    },
                    {
                        "@type": format!("{BT}Pad"),
                        "id": {"value": "pad-sh-b"},
                        "number": "SH",
                        "type": "PT_SMD",
                        "net": {"name": "GND"},
                        "position": {"x_nm": "12000000", "y_nm": "10000000"},
                        "pad_stack": {
                            "type": "PST_NORMAL",
                            "layers": ["BL_F_Cu"],
                            "copper_layers": [{"layer": "BL_F_Cu", "shape": "PSS_RECTANGLE", "size": {"x_nm": "1000000", "y_nm": "2000000"}}]
                        }
                    }
                ]
            }
        });

        // Edit ONLY the second shield pad (`pad-sh-b`) by KIID.
        let sel = pad_selector(&json!({"kind": "pad", "id": "pad-sh-b"}), true)
            .unwrap()
            .unwrap();
        let with = json!({"size": [1.5, 2.5], "shape": "oval"});
        let (mod_fps, expected) = apply_pads_on_footprints(vec![(j1.clone(), Value::Null)], &sel, &with).unwrap();
        assert_eq!(expected.len(), 1);
        assert_eq!(expected[0]["id"], "pad-sh-b");

        // 1. Confirmed readback matches pad-sh-b by KIID (does NOT confuse it with pad-sh-a) and strips `id` from output.
        let (actual, warns) = extract_pad_readback(
            &[json!({"status": {"code": "ISC_OK"}, "item": mod_fps[0].0})],
            &expected,
            &with,
        );
        assert!(warns.is_empty(), "{warns:?}");
        assert_eq!(actual.len(), 1);
        assert_eq!(actual[0]["size"], json!([1.5, 2.5]));
        assert_eq!(actual[0]["shape"], "oval");
        assert!(actual[0].get("id").is_none());
        assert!(actual[0].get("unconfirmed").is_none());

        // 2. If KiCad ignored pad-sh-b's resize (returning original j1), readback flags pad-sh-b specifically.
        let (actual_bad, warns_bad) = extract_pad_readback(
            &[json!({"status": {"code": "ISC_OK"}, "item": j1})],
            &expected,
            &with,
        );
        assert_eq!(actual_bad[0]["size"], json!([1.0, 2.0]));
        assert!(warns_bad.iter().any(|w| w.contains("pad-sh-b") && w.contains("size")), "{warns_bad:?}");

        // 3. ISC_DEFERRED must NOT silently present expected as confirmed actual.
        let (actual_def, warns_def) = extract_pad_readback(
            &[json!({"status": {"code": "ISC_DEFERRED"}, "item": {}})],
            &expected,
            &with,
        );
        assert_eq!(actual_def[0]["deferred"], true);
        assert_eq!(actual_def[0]["unconfirmed"], true);
        assert!(warns_def.iter().any(|w| w.contains("deferred")), "{warns_def:?}");

        // 4. Missing item in UpdateItems response must NOT silently present expected as confirmed actual.
        let (actual_miss, warns_miss) = extract_pad_readback(&[], &expected, &with);
        assert_eq!(actual_miss[0]["unconfirmed"], true);
        assert!(warns_miss.iter().any(|w| w.contains("missing")), "{warns_miss:?}");
    }
}
