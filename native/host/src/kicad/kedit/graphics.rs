//! The common GraphicShape oneof and Text nested inside KiCad's document items.
use super::*;

pub(super) fn row(kind: &str, raw: &Value) -> Value {
    let mut r = json!({"id":raw["id"]["value"].as_str().unwrap_or("")});
    if let Some(layer) = raw["layer"].as_str() {
        r["layer"] = json!(layer_name(layer));
    }
    if kind == "text" {
        let t = &raw["text"];
        let a = &t["attributes"];
        r["text"] = json!(text2(raw));
        r["at"] = xy(&t["position"]);
        r["rot"] = json!(a["angle"]["value_degrees"].as_f64().unwrap_or_default());
        r["size"] = xy(&a["size"]);
        r["justify"] = json!(a["horizontal_alignment"]
            .as_str()
            .unwrap_or("HA_CENTER")
            .trim_start_matches("HA_")
            .to_ascii_lowercase());
        return r;
    }
    let s = &raw["shape"];
    let a = &s["attributes"];
    r["width"] = json!(mm(&a["stroke"]["width"]["value_nm"]));
    r["fill"] = json!(a["fill"]["fill_type"]
        .as_str()
        .is_some_and(|f| f != "GFT_UNFILLED" && f != "GFT_UNKNOWN"));
    let ty = if let Some(rect) = s.get("rectangle") {
        r["from"] = xy(&rect["top_left"]);
        r["to"] = xy(&rect["bottom_right"]);
        let radius = mm(&rect["corner_radius"]["value_nm"]);
        r["radius"] = json!(radius);
        if radius > 0.0 {
            "rounded_rect"
        } else {
            "rect"
        }
    } else if let Some(c) = s.get("circle") {
        let (x, y) = pair(&xy(&c["center"])).unwrap();
        let (u, v) = pair(&xy(&c["radius_point"])).unwrap();
        r["center"] = json!([x, y]);
        r["radius"] = json!((u - x).hypot(v - y));
        "circle"
    } else if let Some(p) = s.get("polygon") {
        r["points"] = Value::Array(
            p["polygons"][0]["outline"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n.get("point").map(xy))
                .collect(),
        );
        "poly"
    } else if let Some(k) = ["segment", "arc", "bezier"]
        .into_iter()
        .find(|k| s[*k].is_object())
    {
        r["from"] = xy(&s[k]["start"]);
        r["to"] = xy(&s[k]["end"]);
        if k == "arc" {
            r["mid"] = xy(&s[k]["mid"]);
        }
        k
    } else if s["ellipse"].is_object() {
        "ellipse"
    } else if s["ellipse_arc"].is_object() {
        "ellipse_arc"
    } else {
        "unknown"
    };
    r["shape_type"] = json!(ty);
    r
}

fn positive(n: &Value) -> Result<f64, String> {
    n.as_f64()
        .filter(|x| *x > 0.)
        .ok_or_else(|| "expected a positive dimension in mm".into())
}

pub(super) fn apply(kind: &str, raw: &mut Value, w: &Value) -> Result<(), String> {
    let schematic = raw["@type"].as_str().is_some_and(|t| t.starts_with(ST));
    for (k, v) in w.as_object().ok_or("expected graphic properties")? {
        match k.as_str() {
            "raw" => merge(raw, v),
            "layer" if !schematic => {
                raw["layer"] = json!(layer_enum(
                    v.as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("layer must be text")?
                ))
            }
            _ if kind == "text" => {
                let t = &mut raw["text"];
                match k.as_str() {
                    "text" => t["text"] = json!(v.as_str().ok_or("text must be a string")?),
                    "at" => t["position"] = point(v, k)?,
                    "rot" => {
                        t["attributes"]["angle"]["value_degrees"] =
                            json!(v.as_f64().ok_or("rot is degrees")?)
                    }
                    "size" => {
                        let size = if v.is_number() {
                            let n = positive(v)?;
                            to_xy(n, n)
                        } else {
                            to_xy(positive(&v[0])?, positive(&v[1])?)
                        };
                        t["attributes"]["size"] = size;
                    }
                    "justify" => {
                        t["attributes"]["horizontal_alignment"] = json!(match v.as_str() {
                            Some("left") => "HA_LEFT",
                            Some("right") => "HA_RIGHT",
                            Some("center") => "HA_CENTER",
                            _ => return Err("justify is left, center or right".into()),
                        })
                    }
                    _ => return Err(format!("invalid text property {k}")),
                }
            }
            "width" => {
                raw["shape"]["attributes"]["stroke"]["width"]["value_nm"] = nm(v
                    .as_f64()
                    .filter(|x| *x >= 0.)
                    .ok_or("width is nonnegative mm")?)
            }
            "fill" => {
                raw["shape"]["attributes"]["fill"]["fill_type"] =
                    json!(if v.as_bool().ok_or("fill is boolean")? {
                        "GFT_FILLED"
                    } else {
                        "GFT_UNFILLED"
                    })
            }
            _ => {}
        }
    }
    if kind == "text" {
        return Ok(());
    }
    let s = &mut raw["shape"];
    let geometry = ["segment", "arc", "circle", "rectangle", "polygon"]
        .into_iter()
        .find(|k| s[*k].is_object())
        .unwrap_or("");
    for (k, v) in w.as_object().unwrap() {
        match (geometry, k.as_str()) {
            (_, "width" | "fill" | "layer" | "raw") => {}
            ("rectangle", "from") => s[geometry]["top_left"] = point(v, k)?,
            ("rectangle", "to") => s[geometry]["bottom_right"] = point(v, k)?,
            ("rectangle", "radius") => {
                s[geometry]["corner_radius"]["value_nm"] = nm(v
                    .as_f64()
                    .filter(|x| *x >= 0.)
                    .ok_or("radius is nonnegative mm")?)
            }
            ("segment" | "arc", "from") => s[geometry]["start"] = point(v, k)?,
            ("segment" | "arc", "to") => s[geometry]["end"] = point(v, k)?,
            ("arc", "mid") => s[geometry]["mid"] = point(v, k)?,
            ("circle", "center" | "radius") => {}
            ("polygon", "points") => {
                let mut nodes = v
                    .as_array()
                    .ok_or("poly needs points")?
                    .iter()
                    .map(|p| Ok(json!({"point":point(p,"points")?})))
                    .collect::<Result<Vec<_>, String>>()?;
                if nodes.first() == nodes.last() {
                    nodes.pop();
                }
                if nodes.len() < 3 || nodes.windows(2).any(|a| a[0] == a[1]) {
                    return Err("poly needs distinct corners".into());
                }
                s[geometry] = json!({"polygons":[{"outline":{"closed":true,"nodes":nodes}}]});
            }
            _ => return Err(format!("invalid {geometry} shape property {k}")),
        }
    }
    if geometry == "circle" && (w.get("center").is_some() || w.get("radius").is_some()) {
        let c = &mut s[geometry];
        let (x, y) = pair(&xy(&c["center"])).unwrap();
        let (u, v) = pair(&xy(&c["radius_point"])).unwrap();
        let (a, b) = if let Some(p) = w.get("center") {
            pair(p).ok_or("center is [x,y]")?
        } else {
            (x, y)
        };
        c["center"] = to_xy(a, b);
        c["radius_point"] = if let Some(r) = w.get("radius") {
            to_xy(a + positive(r)?, b)
        } else {
            to_xy(a + u - x, b + v - y)
        };
    }
    if geometry == "rectangle" {
        let rect = &s[geometry];
        let (x, y) = pair(&xy(&rect["top_left"])).unwrap();
        let (u, v) = pair(&xy(&rect["bottom_right"])).unwrap();
        let span = (u - x).abs().min((v - y).abs());
        if span == 0. || 2. * mm(&rect["corner_radius"]["value_nm"]) > span + 1e-9 {
            return Err(
                "rectangle needs two dimensions and radius at most half the shorter side".into(),
            );
        }
    }
    Ok(())
}

pub(super) fn build(kind: &str, v: &Value, board: bool) -> Result<Value, String> {
    let mut w = v.clone();
    let o = w.as_object_mut().ok_or("shape or text needs an object")?;
    let mut raw = if kind == "text" {
        if !o.contains_key("text") || !o.contains_key("at") {
            return Err("text needs text and at".into());
        }
        if board {
            o.entry("layer").or_insert(json!("F.SilkS"));
        }
        o.entry("size")
            .or_insert(json!(if board { 1.0 } else { 1.27 }));
        json!({"@type":if board{format!("{BT}BoardText")}else{format!("{ST}SchematicText")},"text":{"attributes":{"horizontal_alignment":"HA_CENTER","vertical_alignment":"VA_CENTER"}}})
    } else {
        if !board {
            return Err("shape requires a board".into());
        }
        let ty = o
            .remove("shape_type")
            .or_else(|| o.remove("type"))
            .ok_or("shape needs shape_type")?;
        let (geometry, keys): (&str, &[&str]) = match ty.as_str() {
            Some("segment") => ("segment", &["from", "to"]),
            Some("rect") => ("rectangle", &["from", "to"]),
            Some("rounded_rect" | "slot") => ("rectangle", &["from", "to", "radius"]),
            Some("circle") => ("circle", &["center", "radius"]),
            Some("arc") => ("arc", &["from", "mid", "to"]),
            Some("poly") => ("polygon", &["points"]),
            _ => {
                return Err(
                    "shape_type is segment, rect, rounded_rect, slot, circle, arc or poly".into(),
                )
            }
        };
        for k in keys {
            if !o.contains_key(*k) {
                return Err(format!("{ty} needs {k}"));
            }
        }
        if matches!(ty.as_str(), Some("rounded_rect" | "slot")) {
            positive(&o["radius"])?;
        }
        if !o.contains_key("layer") {
            return Err("shape needs layer".into());
        }
        o.entry("width").or_insert(json!(0.05));
        o.entry("fill").or_insert(json!(false));
        json!({"@type":format!("{BT}BoardGraphicShape"),"shape":{(geometry):{},"attributes":{"stroke":{"style":"SLS_SOLID"}}}})
    };
    apply(kind, &mut raw, &w)?;
    Ok(raw)
}

// Test the actual outline, not the diagonal joining opposite corners.
pub(super) fn near(row: &Value, x: f64, y: f64, r: f64) -> bool {
    use super::super::kroute::{Shape, P};
    let p = P(x, y);
    let pt = |v: &Value| pair(v).map(|(x, y)| P(x, y));
    let filled = row["fill"] == true;
    let radius = row["radius"].as_f64().unwrap_or_default();
    let dist = match row["shape_type"].as_str() {
        Some("circle") => {
            let Some(c) = pt(&row["center"]) else {
                return false;
            };
            p.dist(c) - radius
        }
        Some("poly") => {
            let v: Vec<_> = row["points"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(pt)
                .collect();
            if filled {
                Shape::Poly(v).dist(p)
            } else {
                (0..v.len())
                    .map(|i| Shape::Capsule(v[i], v[(i + 1) % v.len()], 0.).dist(p))
                    .fold(f64::INFINITY, f64::min)
            }
        }
        _ => {
            let (Some(a), Some(b)) = (pt(&row["from"]), pt(&row["to"])) else {
                return false;
            };
            match row["shape_type"].as_str() {
                Some("rect" | "rounded_rect") => {
                    let dx = (x - (a.0 + b.0) / 2.).abs() - (a.0 - b.0).abs() / 2. + radius;
                    let dy = (y - (a.1 + b.1) / 2.).abs() - (a.1 - b.1).abs() / 2. + radius;
                    dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius
                }
                Some("arc") => {
                    let Some(m) = pt(&row["mid"]) else {
                        return false;
                    };
                    // Use the signed sweep through the midpoint to select the correct arc.
                    let (u, v, w, z) = (m.0 - a.0, m.1 - a.1, b.0 - a.0, b.1 - a.1);
                    let d = 2. * (u * z - v * w);
                    if d.abs() < 1e-12 {
                        Shape::Capsule(a, b, 0.).dist(p)
                    } else {
                        let (h, k) = (u * u + v * v, w * w + z * z);
                        let c = P(a.0 + (h * z - v * k) / d, a.1 + (u * k - h * w) / d);
                        let angle = |q: P| (q.1 - c.1).atan2(q.0 - c.0);
                        let sweep = |q: P| {
                            ((angle(q) - angle(a)) * d.signum()).rem_euclid(std::f64::consts::TAU)
                        };
                        if sweep(p) <= sweep(b) {
                            (p.dist(c) - a.dist(c)).abs()
                        } else {
                            p.dist(a).min(p.dist(b))
                        }
                    }
                }
                Some("segment") => Shape::Capsule(a, b, 0.).dist(p),
                _ => return false,
            }
        }
    };
    (if filled { dist.max(0.) } else { dist.abs() })
        <= r + row["width"].as_f64().unwrap_or_default() / 2. + 1e-9
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn graphic_round_trips() {
        for (mut spec, near) in [
            (
                json!({"type":"segment","from":[0,0],"to":[10,0]}),
                json!([5, 0]),
            ),
            (
                json!({"type":"rect","from":[0,0],"to":[10,10]}),
                json!([10, 5]),
            ),
            (
                json!({"type":"rounded_rect","from":[0,0],"to":[10,2],"radius":1}),
                json!([10, 1]),
            ),
            (
                json!({"type":"circle","center":[0,0],"radius":1}),
                json!([0, 1]),
            ),
            (
                json!({"type":"arc","from":[0,0],"mid":[5,5],"to":[10,0]}),
                json!([5, 5]),
            ),
            (
                json!({"type":"poly","points":[[0,0],[10,0],[0,10]]}),
                json!([5, 5]),
            ),
        ] {
            spec["layer"] = json!("Edge.Cuts");
            let mut raw = build("shape", &spec, true).unwrap();
            raw["id"] = json!({"value":"one"});
            let r = row("shape", &raw);
            assert_eq!(r["shape_type"], spec["type"]);
            assert!(
                matches(
                    &json!({"id":["one","two"],"layer":"Edge.Cuts","near":near}),
                    &r
                ),
                "{r}"
            );
            apply(
                "shape",
                &mut raw,
                &json!({"width":0.2,"layer":"F.Cu","fill":true}),
            )
            .unwrap();
            assert!(matches(
                &json!({"width":0.2,"layer":"F.Cu","fill":true}),
                &row("shape", &raw)
            ));
        }
    }
    #[test]
    fn text_by_document() {
        for board in [true, false] {
            let mut raw = build_for(&json!({"text":{"text":"abc","at":[2,3],"size":1}}), board)
                .unwrap()
                .remove(0);
            assert_eq!(
                raw["@type"],
                if board {
                    format!("{BT}BoardText")
                } else {
                    format!("{ST}SchematicText")
                }
            );
            assert_eq!(raw.get("layer").is_some(), board);
            apply(
                "text",
                &mut raw,
                &json!({"text":"xyz","at":[1,0],"rot":90,"justify":"left"}),
            )
            .unwrap();
            assert!(matches(
                &json!({"text":"xyz","rot":90,"justify":"left","at":[1,0],"size":[1,1]}),
                &row("text", &raw)
            ));
        }
    }
}
