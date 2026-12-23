//! A board's surface finish: what the person or agent chose, else what its KiCad stackup says, else lead-free HASL. Never leaded by
//! default: a board ordered with no finish said went out with leaded HASL once, though its KiCad job file said "None".
//! KiCad keeps the finish in the board's stackup (`(copper_finish "...")` in the .kicad_pcb's setup) and writes it into the gerber job
//! file it exports with the gerbers (`GeneralSpecs.Finish` of `*-job.gbrjob`). Its words map to the order catalog's values here.
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{LazyLock, Mutex}};

/// The catalog's finish when nothing says one.
pub const DEFAULT: &str = "hasl_lead_free";

/// KiCad's finish name as the catalog's value; None for "None", "User defined" and finishes the catalog has no value for.
pub fn from_kicad(name: &str) -> Option<&'static str> {
    let n = name.trim().to_ascii_lowercase().replace(['_', '-'], " ");
    let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(match n.as_str() {
        "hal snpb" | "hasl snpb" | "hal" | "hasl" => "hasl",
        "hal lead free" | "hasl lead free" | "lead free hal" | "lead free hasl" | "hal pb free" | "hasl pb free" => "hasl_lead_free",
        "enig" | "enepig" => "enig",
        "osp" => "osp",
        _ => return None,
    })
}

/// The finish a gerber job file names (`GeneralSpecs.Finish`), as KiCad wrote it.
pub fn in_gbrjob(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    v.pointer("/GeneralSpecs/Finish").and_then(Value::as_str).map(str::to_string)
}
/// The finish a .kicad_pcb's stackup names (`(copper_finish "...")`).
pub fn in_pcb(text: &str) -> Option<String> {
    let i = text.find("(copper_finish")?; let rest = text[i + "(copper_finish".len()..].trim_start();
    if let Some(q) = rest.strip_prefix('"') { return q.split('"').next().map(str::to_string) }
    rest.split(|c: char| c == ')' || c.is_whitespace()).next().filter(|s| !s.is_empty()).map(str::to_string)
}

/// The catalog's finish KiCad says for the gerbers in `dir` (their job file), if it says one the catalog has.
pub fn of_gerbers(dir: &Path) -> Option<&'static str> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut jobs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|e| e.to_str()) == Some("gbrjob")).collect(); jobs.sort();
    jobs.iter().find_map(|p| std::fs::read_to_string(p).ok().and_then(|t| in_gbrjob(&t)).and_then(|f| from_kicad(&f)))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PcbFinishStamp {
    mtime_ns: u128,
    len: u64,
}
const PCB_FINISH_CACHE_CAP: usize = 128;
static PCB_FINISH_CACHE: LazyLock<Mutex<HashMap<PathBuf, (PcbFinishStamp, Option<&'static str>)>>> =
    LazyLock::new(Default::default);
#[cfg(test)]
static PCB_FINISH_READ_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn pcb_finish_stamp(pcb: &Path) -> Option<PcbFinishStamp> {
    let m = std::fs::metadata(pcb).ok()?;
    let mtime_ns = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(PcbFinishStamp { mtime_ns, len: m.len() })
}

/// Read up to 512 KB in 8 KB chunks, stopping as soon as `(copper_finish ...)` is found (with its
/// closing quote/delimiter) or the `(setup ...)` block finishes.
fn read_pcb_finish_streaming(pcb: &Path) -> Option<&'static str> {
    use std::io::Read;
    const MAX_BYTES: usize = 512 * 1024;
    const CHUNK: usize = 8 * 1024;
    let mut f = std::fs::File::open(pcb).ok()?;
    let mut buf = Vec::with_capacity(CHUNK);
    let mut chunk = [0u8; CHUNK];
    let mut setup_start: Option<usize> = None;
    let mut setup_depth: u32 = 0;
    let mut in_str = false;
    let mut esc = false;
    let mut scan_pos: usize = 0;

    while buf.len() < MAX_BYTES {
        let want = CHUNK.min(MAX_BYTES - buf.len());
        let n = f.read(&mut chunk[..want]).ok()?;
        if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);

        // Check if `(copper_finish` has appeared AND its value is complete (has closing `"` or `)`).
        let text = String::from_utf8_lossy(&buf);
        if let Some(i) = text.find("(copper_finish") {
            let rest = text[i + "(copper_finish".len()..].trim_start();
            let complete = if let Some(q) = rest.strip_prefix('"') {
                q.contains('"')
            } else {
                rest.contains(|c: char| c == ')' || c.is_whitespace())
            };
            if complete {
                return in_pcb(&text).and_then(|name| from_kicad(&name));
            }
        }

        // Track `(setup ...)` so if a board has a `(setup ...)` block with no `(copper_finish ...)`,
        // we stop reading immediately once `(setup ...)` closes instead of reading 512 KB of footprints/segments.
        if setup_start.is_none() {
            if let Some(pos) = buf.windows(6).position(|w| w == b"(setup") {
                if buf.get(pos + 6).is_some_and(|&c| c <= 32 || c == b'(' || c == b')') {
                    setup_start = Some(pos);
                    setup_depth = 1;
                    scan_pos = pos + 6;
                }
            }
        }
        if setup_start.is_some() {
            while scan_pos < buf.len() {
                let c = buf[scan_pos];
                scan_pos += 1;
                if in_str {
                    if esc { esc = false; }
                    else if c == b'\\' { esc = true; }
                    else if c == b'"' { in_str = false; }
                } else {
                    match c {
                        b'"' => in_str = true,
                        b'(' => setup_depth += 1,
                        b')' => {
                            setup_depth -= 1;
                            if setup_depth == 0 {
                                // `(setup ...)` closed without `(copper_finish ...)`.
                                let text = String::from_utf8_lossy(&buf);
                                return in_pcb(&text).and_then(|name| from_kicad(&name));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    in_pcb(&String::from_utf8_lossy(&buf)).and_then(|name| from_kicad(&name))
}

/// The catalog's finish a KiCad board's stackup says, if it says one the catalog has.
pub fn of_pcb(pcb: &Path) -> Option<&'static str> {
    let stamp = pcb_finish_stamp(pcb)?;
    {
        let g = PCB_FINISH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(st, val)) = g.get(pcb) {
            if st == stamp {
                return val;
            }
        }
    }
    #[cfg(test)]
    PCB_FINISH_READ_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let val = read_pcb_finish_streaming(pcb);
    {
        let mut g = PCB_FINISH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= PCB_FINISH_CACHE_CAP && !g.contains_key(pcb) {
            g.clear();
        }
        g.insert(pcb.to_path_buf(), (stamp, val));
    }
    val
}

/// The finish a board is made with: the one chosen (a board's `options.finish`) wins, then KiCad's, then lead-free HASL.
pub fn resolve(chosen: Option<&str>, kicad: Option<&str>) -> String {
    chosen.map(str::trim).filter(|s| !s.is_empty()).or(kicad).unwrap_or(DEFAULT).to_string()
}
/// Board kinds whose options take a finish from KiCad (flex, rogers and ptfe have no HASL: their own catalog defaults hold; a copper-core
/// board is OSP only and has no `finish` option at all, so one filled in would be refused by `settings::order::validate_manifest`).
pub fn takes(kind: &str) -> bool { matches!(kind, "pcb" | "hdi" | "aluminum") }
/// A board's options with its finish said: kept when chosen, else KiCad's (when the kind can be made with it), else the default.
/// `None` when the options needed nothing (a finish already there, or a kind this does not fill).
/// A plain `hasl` an agent wrote is read as lead-free (it was the catalog's first value, so agents wrote it for "no finish said"; the
/// ordering side reads it so too): only the board's KiCad stackup saying HAL SnPb keeps it leaded. Asking for leaded otherwise goes
/// through the notes for manufacturing.
pub fn fill(kind: &str, options: &Value, kicad: Option<&str>) -> Option<Value> {
    if !takes(kind) { return None }
    let chosen = options.get("finish").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if chosen == "hasl" && kicad != Some("hasl") { let mut o = options.clone(); o["finish"] = json!("hasl_lead_free"); return Some(o) }
    if !chosen.is_empty() { return None }
    let mut o = if options.is_object() { options.clone() } else { json!({}) };
    // an aluminum board is HASL only: a KiCad ENIG or OSP on one is not something it can be made with, so the default holds
    let k = kicad.filter(|f| kind != "aluminum" || f.starts_with("hasl"));
    o["finish"] = json!(resolve(None, k)); Some(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What `fill` writes is something the quote's validation accepts: every kind it fills has a `finish` option, and no other kind is filled.
    #[test] fn a_filled_finish_passes_the_manifest_validation_for_every_board_kind() {
        for kind in crate::fab::model::KINDS {
            let options = fill(kind, &json!({}), Some("enig")).unwrap_or(json!({}));
            assert_eq!(takes(kind), options.get("finish").is_some(), "{kind}");
            let m = json!({"parts": [{"kind": kind, "options": options}]});
            assert_eq!(crate::settings::order::validate_manifest(&m, &[]), Vec::<String>::new(), "{kind}");
        }
        assert_eq!(fill("copper_core", &json!({}), Some("hasl")), None, "a copper-core board has no finish option");
    }

    #[test] fn of_pcb_caches_by_stamp_invalidates_on_edit_and_stops_after_setup() {
        let d = crate::plat::tmp::dir("fab-finish-cache");
        let pcb = d.join("board.kicad_pcb");
        let mut body = String::from("(kicad_pcb (version 20241229)\n  (setup (stackup (copper_finish \"ENIG\")))\n");
        for i in 0..4000 {
            body.push_str(&format!("  (segment (start 0 0) (end 1 1) (width 0.2) (layer \"F.Cu\") (net {i}))\n"));
        }
        body.push_str(")\n");
        std::fs::write(&pcb, &body).unwrap();

        let r0 = PCB_FINISH_READ_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(of_pcb(&pcb), Some("enig"));
        let r1 = PCB_FINISH_READ_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(r1 - r0, 1, "cold call reads file once");

        // Warm call hits cache (0 file reads).
        assert_eq!(of_pcb(&pcb), Some("enig"));
        let r2 = PCB_FINISH_READ_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(r2 - r1, 0, "warm call must hit stamp cache");

        // Edit file to change finish to HAL SnPb (changes len/mtime): invalidates cache.
        let body2 = body.replacen("(copper_finish \"ENIG\")", "(copper_finish \"HAL SnPb\")", 1);
        std::fs::write(&pcb, &body2).unwrap();
        assert_eq!(of_pcb(&pcb), Some("hasl"));
        let r3 = PCB_FINISH_READ_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(r3 - r2, 1, "edited file must invalidate cache");

        // Board with (setup ...) and no (copper_finish ...) returns None and caches None.
        let body3 = body.replacen("(copper_finish \"ENIG\")", "", 1);
        std::fs::write(&pcb, &body3).unwrap();
        assert_eq!(of_pcb(&pcb), None);
        let r4 = PCB_FINISH_READ_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(r4 - r3, 1);
        assert_eq!(of_pcb(&pcb), None);
        assert_eq!(PCB_FINISH_READ_COUNT.load(std::sync::atomic::Ordering::Relaxed), r4, "None result must also be cached");

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    #[ignore]
    fn bench_of_pcb_multimb_old_vs_streaming_and_cached() {
        use std::io::Read;
        fn old_of_pcb(pcb: &Path) -> Option<&'static str> {
            let mut s = Vec::new();
            std::fs::File::open(pcb).ok()?.take(512 * 1024).read_to_end(&mut s).ok()?;
            in_pcb(&String::from_utf8_lossy(&s)).and_then(|f| from_kicad(&f))
        }
        let d = crate::plat::tmp::dir("fab-finish-bench");
        let pcb = d.join("big.kicad_pcb");
        let mut body = String::with_capacity(4 * 1024 * 1024);
        body.push_str("(kicad_pcb (version 20241229)\n  (setup (stackup (layer \"F.Cu\" (type \"copper\")) (copper_finish \"ENIG\")))\n");
        for i in 0..50_000 {
            body.push_str(&format!("  (segment (start 10.1 20.2) (end 30.3 40.4) (width 0.2) (layer \"F.Cu\") (net {i}))\n"));
        }
        body.push_str(")\n");
        std::fs::write(&pcb, &body).unwrap();

        assert_eq!(old_of_pcb(&pcb), Some("enig"));
        assert_eq!(read_pcb_finish_streaming(&pcb), Some("enig"));
        assert_eq!(of_pcb(&pcb), Some("enig"));

        let iters = 500;
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(old_of_pcb(&pcb));
        }
        let old_us = t_old.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t_stream = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(read_pcb_finish_streaming(&pcb));
        }
        let stream_us = t_stream.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t_cached = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(of_pcb(&pcb));
        }
        let cached_us = t_cached.elapsed().as_secs_f64() * 1e6 / iters as f64;

        eprintln!(
            "FAB_FINISH_OF_PCB_BENCH ({:.2} MB): old_512k={old_us:.1}us | streaming={stream_us:.1}us ({:.1}x) | cached={cached_us:.1}us ({:.1}x)",
            body.len() as f64 / (1024.0 * 1024.0),
            old_us / stream_us.max(0.001),
            old_us / cached_us.max(0.001),
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
