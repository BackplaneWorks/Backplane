//! Excellon drill files to holes: the header's tools (T1C0.300), units (METRIC / INCH, with LZ / TZ and a FORMAT), then hits and slots
//! (G85 between two points, or a routed G00..M15 G01.. M16). Decimal coordinates as KiCad writes them, and the integer forms of older
//! tools. A combined file names the plating of each tool with TA.AperFunction. A line it cannot read is reported and the rest is read.
use std::collections::HashMap;

pub type P = (f64, f64);

#[derive(Clone, Debug, PartialEq)]
pub enum Hole { Drill { c: P, d: f64 }, Slot { a: P, b: P, d: f64 } }

#[derive(Debug, Default)]
pub struct Drills {
    /// Shape, source line, and plating specified by the tool definition.
    pub holes: Vec<(Hole, usize, Option<bool>)>,
    pub plated: Option<bool>, mixed: bool, pub span: Option<(u32, u32)>, pub errors: Vec<(usize, String)>,
}

impl Drills {
    /// Fallback for a tool without a plating attribute. Mixed files have no default.
    pub fn file_plating(&self, file: &str) -> Option<bool> {
        if self.mixed { return None }
        self.plated.or_else(|| {
            let stem = std::path::Path::new(file).file_stem()?.to_str()?;
            let suffix = stem.rsplit(|c: char| !c.is_ascii_alphanumeric()).next()?;
            if suffix.eq_ignore_ascii_case("NPTH") { Some(false) }
            else if suffix.eq_ignore_ascii_case("PTH") { Some(true) }
            else { None }
        })
    }
}

fn plating(function: &str) -> Option<bool> {
    match function.split(',').next()?.trim() { "Plated" => Some(true), "NonPlated" => Some(false), _ => None }
}

fn parse_format_comment(f: &str) -> Option<(u32, u32)> {
    let bytes = f.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' && i > 0 && i + 1 < bytes.len() {
            if let (Some(a), Some(c)) = ((bytes[i - 1] as char).to_digit(10), (bytes[i + 1] as char).to_digit(10)) {
                if (1..=6).contains(&a) && (1..=6).contains(&c) { return Some((a, c)) }
            }
        }
    }
    for tok in f.split(|c: char| !matches!(c, '0' | '.')) {
        if let Some((a, b)) = tok.split_once('.') {
            if !a.is_empty() && !b.is_empty() && a.bytes().all(|c| c == b'0') && b.bytes().all(|c| c == b'0')
                && a.len() <= 6 && b.len() <= 6
            {
                return Some((a.len() as u32, b.len() as u32));
            }
        }
    }
    let d: Vec<u32> = f.chars().filter_map(|c| c.to_digit(10)).collect();
    if d.len() >= 2 {
        let (a, b) = (d[d.len() - 2], d[d.len() - 1]);
        if (1..=6).contains(&a) && (1..=6).contains(&b) { return Some((a, b)) }
    }
    None
}

pub fn parse(text: &str) -> Drills {
    let mut out = Drills::default();
    let (mut metric, mut lz, mut fmt, mut fmt_explicit) = (true, true, (3u32, 3u32), false);
    let mut tools: HashMap<u32, (f64, Option<bool>)> = HashMap::new();
    let mut next_plating = None;
    let (mut tool, mut x, mut y) = (0u32, 0.0f64, 0.0f64);
    let mut routing = false;
    let mut header = None;
    let mut ended = false;
    let mut last_line = 0usize;
    for (n, raw) in text.lines().enumerate() {
        let line = n + 1;
        let l = raw.trim();
        if l.is_empty() { continue }
        last_line = line;
        if let Some(c) = l.strip_prefix(';') {
            // KiCad writes X2 attributes as comments: ";#@! TF.FileFunction,Plated,1,4,PTH"
            let c = c.trim().trim_start_matches("#@!").trim();
            if let Some(f) = c.strip_prefix("TF.FileFunction,") {
                let mut fields = f.split(',').map(str::trim);
                out.mixed = fields.next() == Some("MixedPlating");
                out.plated = plating(f);
                if let Some(first) = fields.next() {
                    let layer = |s: &str| s.parse::<u32>().ok().filter(|&v| v > 0);
                    match (layer(first), fields.next().and_then(layer)) {
                        (Some(a), Some(b)) => out.span = Some((a.min(b), a.max(b))),
                        _ => out.errors.push((line, format!("invalid drill layer span in {f}"))),
                    }
                }
            }
            if let Some(f) = c.strip_prefix("TA.AperFunction,") { next_plating = plating(f) }
            if c == "TD" || c == "TD.AperFunction" { next_plating = None }
            if let Some(f) = c.strip_prefix("FORMAT").or_else(|| c.strip_prefix("FILE_FORMAT")) {
                if let Some(parsed) = parse_format_comment(f) { fmt = parsed; fmt_explicit = true; }
            }
            continue
        }
        match l {
            "M48" => { header = Some(line); continue }
            "%" | "M95" => { header = None; continue }
            "M30" | "M00" => {
                if routing { out.errors.push((line, "unclosed drill route".into())); routing = false; }
                ended = true;
                break
            }
            "ICI,ON" | "G91" => { out.errors.push((line, "incremental drill coordinates are not supported".into())); continue }
            "G05" | "M16" | "M17" => { routing = false; continue }
            "G90" | "M71" | "M72" | "FMAT,2" | "G93X0Y0" | "ICI,OFF" | "G40" => { if l == "M72" { metric = false } if l == "M71" { metric = true } continue }
            _ => {}
        }
        if l.starts_with("METRIC") || l.starts_with("INCH") {
            metric = l.starts_with("METRIC");
            lz = !l.contains("TZ");
            if let Some(f) = l.split(',').find(|p| p.contains('.') && p.chars().all(|c| c == '0' || c == '.')) {
                let (a, b) = f.split_once('.').unwrap();
                fmt = (a.len() as u32, b.len() as u32);
                fmt_explicit = true;
            } else if !fmt_explicit && (!l.contains(',') || l.split(',').nth(1).map_or(false, |p| p == "LZ" || p == "TZ")) {
                fmt = if metric { (3, 3) } else { (2, 4) };
            }
            continue
        }
        let k = if metric { 1.0 } else { 25.4 };
        let num = |s: &str| -> Option<f64> {
            if s.contains('.') { return s.parse::<f64>().ok().map(|v| v * k) }
            let (neg, d) = match s.strip_prefix('-') { Some(d) => (true, d), None => (false, s.strip_prefix('+').unwrap_or(s)) };
            if d.is_empty() || !d.bytes().all(|c| c.is_ascii_digit()) { return None }
            let d = if lz { format!("{d:0<w$}", w = (fmt.0 + fmt.1) as usize) } else { d.to_string() };
            let v = d.parse::<f64>().ok()? / 10f64.powi(fmt.1 as i32) * k;
            Some(if neg { -v } else { v })
        };
        if let Some(t) = l.strip_prefix('T') {
            // T1C0.300 (a definition, in the header or not), T1 (a choice), T0 (none)
            let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
            let Ok(id) = digits.parse::<u32>() else { out.errors.push((line, format!("tool {l}"))); continue };
            let rest = &t[digits.len()..];
            if let Some(cp) = rest.find('C') {
                let d: String = rest[cp + 1..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
                let plated = next_plating.take();
                if matches!((out.plated, plated), (Some(a), Some(b)) if a != b) {
                    out.errors.push((line, format!("plating of T{id} conflicts with the file")));
                }
                match d.parse::<f64>() {
                    Ok(v) if v.is_finite() && v > 0.0 => { tools.insert(id, (v * k, plated)); }
                    _ => out.errors.push((line, format!("tool size in {l}"))),
                }
            }
            if header.is_none() { tool = id }
            continue
        }
        if header.is_some() { continue }
        // a hit, a slot, or a route
        let word = |s: &str, k: char| -> Option<String> { let p = s.find(k)?; Some(s[p + 1..].chars().take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.')).collect()) };
        let at = |s: &str, x0: f64, y0: f64| -> Option<P> { Some((match word(s, 'X') { Some(v) => num(&v)?, None => x0 }, match word(s, 'Y') { Some(v) => num(&v)?, None => y0 })) };
        let (d, plated) = tools.get(&tool).map_or((None, None), |&(d, p)| (Some(d), p));
        if let Some((a, b)) = l.split_once("G85") {
            let (Some(p), Some(dd)) = (at(a, x, y), d) else { out.errors.push((line, format!("slot {l}"))); continue };
            let Some(q) = at(b, p.0, p.1) else { out.errors.push((line, format!("slot {l}"))); continue };
            out.holes.push((Hole::Slot { a: p, b: q, d: dd }, line, plated)); x = q.0; y = q.1;
            continue
        }
        if let Some(s) = l.strip_prefix("G00") {
            match at(s, x, y) {
                Some(p) if !routing && s.starts_with(['X', 'Y']) => { x = p.0; y = p.1; }
                _ => out.errors.push((line, format!("rapid move {l}"))),
            }
            continue
        }
        if l == "M15" { routing = true; continue }
        if l.starts_with("G01") || (routing && l.starts_with(['X', 'Y'])) {
            let s = l.strip_prefix("G01").unwrap_or(l);
            match (at(s, x, y), d) {
                (Some(p), Some(dd)) if routing && s.starts_with(['X', 'Y']) => {
                    out.holes.push((Hole::Slot { a: (x, y), b: p, d: dd }, line, plated));
                    x = p.0; y = p.1;
                }
                _ => out.errors.push((line, format!("route {l}"))),
            }
            continue
        }
        if l.starts_with('X') || l.starts_with('Y') {
            let Some(p) = at(l, x, y) else { out.errors.push((line, format!("hit {l}"))); continue };
            x = p.0; y = p.1;
            match d { Some(dd) => out.holes.push((Hole::Drill { c: p, d: dd }, line, plated)), None => out.errors.push((line, format!("a hit with tool T{tool}, which is not defined"))) }
            continue
        }
        out.errors.push((line, format!("unknown line {l}")));
    }
    if let Some(line) = header { out.errors.push((line, "unclosed drill header".into())) }
    else if routing { out.errors.push((last_line.max(1), "unclosed drill route".into())) }
    else if !ended { out.errors.push((last_line.max(1), "truncated drill file (missing M30/M00)".into())) }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const KICAD: &str = "M48\n; DRILL file {KiCad 10.99} date 2026-11-12\n; FORMAT={-:-/ absolute / metric / decimal}\n; #@! TF.FileFunction,Plated,1,4,PTH\nFMAT,2\nMETRIC\n; #@! TA.AperFunction,Plated,PTH,ViaDrill\nT1C0.300\nT2C1.000\n%\nG90\nG05\nT1\nX101.5Y-52.25\nX102.0Y-52.25\nT2\nX110.0Y-60.0\nX110.0Y-58.0G85X110.0Y-56.0\nM30\n";
    #[test] fn reads_kicad_drills() {
        let d = parse(KICAD);
        assert!(d.errors.is_empty(), "{:?}", d.errors);
        assert_eq!(d.plated, Some(true), "KiCad's X2 attribute in a #@! comment");
        assert_eq!(d.holes.iter().map(|h| h.0.clone()).collect::<Vec<_>>(), vec![
            Hole::Drill { c: (101.5, -52.25), d: 0.3 }, Hole::Drill { c: (102.0, -52.25), d: 0.3 }, Hole::Drill { c: (110.0, -60.0), d: 1.0 }, Hole::Slot { a: (110.0, -58.0), b: (110.0, -56.0), d: 1.0 }]);
    }
    #[test] fn mixed_tools_keep_their_own_plating_for_hits_slots_and_routes() {
        let d = parse("M48\n; #@! TF.FileFunction,MixedPlating,1,2\nMETRIC\n\
            ; #@! TA.AperFunction,NonPlated,NPTH,ComponentDrill\nT1C1.000\nT2C1.000\n\
            ; #@! TA.AperFunction,Plated,PTH,ComponentDrill\nT3C1.000\n%\n\
            T3\nX0.0Y0.0\nT1\nX0.0Y1.0G85X0.0Y2.0\nG00X0.0Y3.0\nM15\nG01Y4.0\nM16\nT2\nX1.0Y2.0\nT3\nX1.0Y3.0\nM30\n");
        assert!(d.errors.is_empty(), "{:?}", d.errors);
        assert_eq!(d.file_plating("test-PTH.drl"), None);
        assert_eq!(parse("").file_plating("test_npth.drl"), Some(false));
        assert_eq!(parse("").file_plating("test-depth.drl"), None);
        assert_eq!(parse("").file_plating("PTH-board-NPTH.drl"), Some(false));
        assert_eq!(parse("").file_plating("board-NPTH-unknown.drl"), None);
        assert_eq!(d.span, Some((1, 2)));
        assert!(!parse(&KICAD.replace("1,4,PTH", "1,?,PTH")).errors.is_empty());
        assert_eq!(d.holes.iter().map(|h| h.2).collect::<Vec<_>>(), [Some(true), Some(false), Some(false), None, Some(true)]);
        assert!(!parse(&KICAD.replace("TA.AperFunction,Plated", "TA.AperFunction,NonPlated")).errors.is_empty());
    }
    #[test] fn integer_coordinates_and_routes() {
        // inches, leading zeros kept (trailing omitted), 2.4
        let d = parse("M48\nINCH,LZ\nT01C0.0400\n%\nT01\nX01Y005\nG00X0Y0\nM15\nG01X02\nM16\nM30\n");
        assert!(d.errors.is_empty(), "{:?}", d.errors);
        assert_eq!(d.holes[0].0, Hole::Drill { c: (25.4, 12.7), d: 1.016 });
        assert!(matches!(d.holes[1].0, Hole::Slot { a: (x0, _), b: (x1, _), .. } if x0 == 0.0 && (x1 - 50.8).abs() < 1e-9));
        let modal = parse("M48\nMETRIC\nT1C0.4\n%\nT1\nG00X0.0Y-1.0\nM15\nG01X1.0\nY1.0\nM16\nX2.0Y0.0\nM30\n");
        assert!(modal.errors.is_empty(), "{:?}", modal.errors);
        assert_eq!(modal.holes[1].0, Hole::Slot { a: (1., -1.), b: (1., 1.), d: 0.4 });
        assert!(matches!(modal.holes[2].0, Hole::Drill { .. }));
        let bad = parse("M48\nMETRIC\nT1C0.3\n%\nT1\nX1.0Y1.0\nXabc\nT9\nX2.0Y2.0\nM30\n");
        assert_eq!(bad.holes.len(), 1); assert_eq!(bad.errors.iter().map(|e| e.0).collect::<Vec<_>>(), [7, 9]);
    }
}
