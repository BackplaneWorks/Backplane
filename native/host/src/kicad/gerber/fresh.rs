//! Fresh-export comparison for `gerbers_match`: builds a deterministic comparison JSON from kept fab files and a fresh KiCad export.
//! Pure over `(name, text)` pairs (std, serde_json, and `super::{excellon, names}` only, so `bin/bp-plot` compiles cleanly too).
use super::{excellon, names};
use serde_json::{json, Value};

fn fnv1a64(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn extract_attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.strip_prefix("%TF.").or_else(|| line.strip_prefix("G04 #@! TF."))?;
    let val = rest.strip_prefix(key)?.strip_prefix(',')?;
    Some(val.trim_end_matches("%").trim_end_matches('*'))
}

fn gerber_row(name: &str, text: &str) -> Value {
    let mut func = "";
    let mut fmt = "";
    let mut writer = "";
    let mut draw: Vec<&str> = vec![];
    for raw in text.split('\n') {
        let l = raw.strip_suffix('\r').unwrap_or(raw);
        if func.is_empty() { if let Some(v) = extract_attr(l, "FileFunction") { func = v; } }
        if fmt.is_empty() && l.starts_with("%FS") { fmt = l; }
        if writer.is_empty() { if let Some(v) = extract_attr(l, "GenerationSoftware") { writer = v; } }
        if !(l.starts_with("G04") || l.starts_with("%TF.") || l.starts_with("%TA.") || l.starts_with("%TO.") || l.starts_with("%TD")) {
            draw.push(l);
        }
    }
    while draw.last().is_some_and(|l| l.is_empty()) { draw.pop(); }
    let joined = draw.join("\n");
    json!({
        "name": name,
        "function": func,
        "format": fmt,
        "writer": writer,
        "drawing": fnv1a64(joined.as_bytes()),
        "lines": draw.len(),
    })
}

/// Inspect kept Gerber files' `%FS` coordinate format to choose `--precision 5` vs default 6 when exporting fresh.
/// Errors if kept Gerbers mix different coordinate formats.
pub fn precision5(kept: &[(String, String)]) -> Result<bool, String> {
    let mut seen = "";
    for (name, text) in kept {
        if !names::is_gerber(name) { continue }
        for raw in text.split('\n') {
            let l = raw.strip_suffix('\r').unwrap_or(raw);
            if l.starts_with("%FS") {
                if seen.is_empty() { seen = l; }
                else if seen != l { return Err("the files do not share one coordinate format, so they cannot be compared: export them again".into()) }
                break
            }
        }
    }
    Ok(seen.contains("45Y45") || seen.contains("35Y35"))
}

fn parse_holes(files: &[(String, String)]) -> Result<(Vec<String>, Vec<(f64, f64, f64)>), String> {
    let mut drill_names = vec![];
    let mut out = vec![];
    for (name, text) in files {
        if !names::is_drill(name) { continue }
        drill_names.push(name.clone());
        let d = excellon::parse(text);
        if let Some((line, what)) = d.errors.first() {
            return Err(format!("{name}:{line}: {what}: the drill file could not be read fully"));
        }
        for (h, _) in d.holes {
            match h {
                excellon::Hole::Drill { c: (x, y), d } => out.push((d, x, y)),
                excellon::Hole::Slot { a: (x1, y1), b: (x2, y2), d } => out.push((d, (x1 + x2) * 0.5, (y1 + y2) * 0.5)),
            }
        }
    }
    Ok((drill_names, out))
}

fn unmatched(a: &[(f64, f64, f64)], b: &[(f64, f64, f64)]) -> Vec<(f64, f64, f64)> {
    const TOL: f64 = 0.005;
    let mut left: Vec<(f64, f64, f64)> = b.to_vec();
    let mut miss = vec![];
    for &h in a {
        if let Some(j) = left.iter().position(|q| (q.0 - h.0).abs() <= TOL && (q.1 - h.1).abs() <= TOL && (q.2 - h.2).abs() <= TOL) {
            left.remove(j);
        } else {
            miss.push(h);
        }
    }
    miss
}

fn say_hole(h: &(f64, f64, f64)) -> String { format!("{:.3} mm at {:.3}, {:.3}", h.0, h.1, h.2) }

/// Build the comparison report handed to `missions::gates::gerbers_match` from kept and fresh `(name, text)` file lists.
pub fn report(folder: &str, kept: &[(String, String)], fresh: &[(String, String)]) -> Result<Value, String> {
    let mut kg = vec![];
    let mut seen_fmt = String::new();
    for (name, text) in kept {
        if !names::is_gerber(name) { continue }
        let row = gerber_row(name, text);
        let func = row["function"].as_str().unwrap_or("");
        let kind = func.split(',').next().unwrap_or("").trim().to_ascii_lowercase();
        if matches!(kind.as_str(), "plated" | "nonplated") {
            return Err(format!("the drill files in {folder} are Gerbers, which this check does not read"));
        }
        if func.is_empty() {
            return Err(format!("{name} does not say which layer it is"));
        }
        let fmt = row["format"].as_str().unwrap_or("");
        if !fmt.is_empty() {
            if seen_fmt.is_empty() { seen_fmt = fmt.to_string(); }
            else if seen_fmt != fmt { return Err(format!("the files in {folder} do not share one coordinate format, so they cannot be compared: export them again")) }
        }
        kg.push(row);
    }
    let mut fg = vec![];
    for (name, text) in fresh {
        if !names::is_gerber(name) { continue }
        fg.push(gerber_row(name, text));
    }
    let (kept_drill_files, kh) = parse_holes(kept)?;
    let (_, fh) = parse_holes(fresh)?;
    let missing = unmatched(&fh, &kh);
    let extra = unmatched(&kh, &fh);
    Ok(json!({
        "folder": folder,
        "kept": kg,
        "fresh": fg,
        "holes": {
            "files": kept_drill_files,
            "kept": kh.len(),
            "fresh": fh.len(),
            "missing_n": missing.len(),
            "missing": missing.iter().take(20).map(say_hole).collect::<Vec<_>>(),
            "extra_n": extra.len(),
            "extra": extra.iter().take(20).map(say_hole).collect::<Vec<_>>(),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP_A: &str = "%TF.GenerationSoftware,KiCad,Pcbnew,10.99*%\n%TF.CreationDate,2026-12-05T21:00:00-08:00*%\n%TF.FileFunction,Copper,L1,Top*%\n%FSLAX46Y46*%\nG04 Created by KiCad date 2026-12-05*\n%MOMM*%\n%ADD10C,1.000000*%\n%TO.N,GND*%\nD10*\nX10000000Y20000000D03*\nM02*\n";
    const TOP_B: &str = "G04 #@! TF.GenerationSoftware,KiCad,Pcbnew,10.99*\nG04 #@! TF.CreationDate,2026-12-06T09:30:00-08:00*\nG04 #@! TF.FileFunction,Copper,L1,Top*\n%FSLAX46Y46*%\nG04 Created by KiCad date 2026-12-06*\n%MOMM*%\n%ADD10C,1.000000*%\nD10*\nX10000000Y20000000D03*\nM02*\n";
    const TOP_PAD: &str = "%TF.GenerationSoftware,KiCad,Pcbnew,10.99*%\n%TF.FileFunction,Copper,L1,Top*%\n%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,1.200000*%\nD10*\nX10000000Y20000000D03*\nM02*\n";

    #[test] fn dates_and_attributes_do_not_change_a_drawing() {
        let r = report("mfg/gerbers", &[("top.gtl".into(), TOP_A.into())], &[("top.gtl".into(), TOP_B.into())]).unwrap();
        assert_eq!(r["kept"][0]["function"], "Copper,L1,Top");
        assert_eq!(r["fresh"][0]["function"], "Copper,L1,Top");
        assert_eq!(r["kept"][0]["drawing"], r["fresh"][0]["drawing"]);
        assert_eq!(precision5(&[("top.gtl".into(), TOP_A.into())]), Ok(false));
    }
    #[test] fn a_changed_pad_changes_it() {
        let r = report("mfg/gerbers", &[("top.gtl".into(), TOP_A.into())], &[("top.gtl".into(), TOP_PAD.into())]).unwrap();
        assert_ne!(r["kept"][0]["drawing"], r["fresh"][0]["drawing"]);
    }
    #[test] fn inch_and_metric_drill_files_name_the_same_holes() {
        let metric = "M48\nMETRIC\nT1C0.800\n%\nT1\nX25.400Y-50.800\nM30\n";
        let inch = "M48\nINCH\nT1C0.0315\n%\nT1\nX1.0000Y-2.0000\nM30\n";
        let r = report("mfg/gerbers", &[("top.gtl".into(), TOP_A.into()), ("b.drl".into(), inch.into())], &[("top.gtl".into(), TOP_B.into()), ("b.drl".into(), metric.into())]).unwrap();
        assert_eq!((&r["holes"]["kept"], &r["holes"]["fresh"], &r["holes"]["missing_n"], &r["holes"]["extra_n"]), (&json!(1), &json!(1), &json!(0), &json!(0)));
    }
    #[test] fn a_drill_file_that_does_not_read_is_said() {
        let bad = "M48\nMETRIC\nTbad\n%\nM30\n";
        let err = report("mfg/gerbers", &[("b.drl".into(), bad.into())], &[("top.gtl".into(), TOP_B.into())]).unwrap_err();
        assert!(err.starts_with("b.drl:3:") && err.ends_with(": the drill file could not be read fully"), "{err}");
    }
}
