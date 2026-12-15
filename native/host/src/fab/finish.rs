//! A board's surface finish: what the person or agent chose, else what its KiCad stackup says, else lead-free HASL. Never leaded by
//! default: a board ordered with no finish said went out with leaded HASL once, though its KiCad job file said "None".
//! KiCad keeps the finish in the board's stackup (`(copper_finish "...")` in the .kicad_pcb's setup) and writes it into the gerber job
//! file it exports with the gerbers (`GeneralSpecs.Finish` of `*-job.gbrjob`). Its words map to the order catalog's values here.
use serde_json::{json, Value};
use std::path::Path;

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
/// The catalog's finish a KiCad board's stackup says, if it says one the catalog has.
pub fn of_pcb(pcb: &Path) -> Option<&'static str> {
    use std::io::Read;
    let mut s = Vec::new(); std::fs::File::open(pcb).ok()?.take(512 * 1024).read_to_end(&mut s).ok()?;
    in_pcb(&String::from_utf8_lossy(&s)).and_then(|f| from_kicad(&f))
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
    #[test] fn kicads_finish_names_map_to_the_catalog_and_none_to_nothing() {
        for (k, v) in [("HAL SnPb", Some("hasl")), ("HAL lead-free", Some("hasl_lead_free")), ("ENIG", Some("enig")), ("ENEPIG", Some("enig")), ("OSP", Some("osp")),
            ("None", None), ("User defined", None), ("Immersion tin", None), ("", None)] { assert_eq!(from_kicad(k), v, "{k}") }
    }
    #[test] fn the_finish_is_read_from_a_job_file_and_a_board() {
        let job = r#"{"Header":{"GenerationSoftware":{"Application":"Pcbnew"}},"GeneralSpecs":{"ProjectId":{"Name":"a"},"LayerNumber":2,"BoardThickness":1.6,"Finish":"None"}}"#;
        assert_eq!(in_gbrjob(job).as_deref(), Some("None")); assert_eq!(in_gbrjob(job).and_then(|f| from_kicad(&f)), None, "None says nothing: the default holds");
        assert_eq!(in_gbrjob(&job.replace("\"None\"", "\"HAL SnPb\"")).and_then(|f| from_kicad(&f)), Some("hasl"));
        let pcb = "(kicad_pcb\n\t(setup\n\t\t(stackup\n\t\t\t(layer \"F.Cu\" (type \"copper\"))\n\t\t\t(copper_finish \"ENIG\")\n\t\t\t(dielectric_constraints no)\n\t\t)\n\t)\n)";
        assert_eq!(in_pcb(pcb).as_deref(), Some("ENIG")); assert_eq!(in_pcb("(kicad_pcb (setup))"), None);
        let t = crate::plat::tmp::dir("finish-gbr"); std::fs::write(t.join("a-job.gbrjob"), job.replace("\"None\"", "\"HAL lead-free\"")).unwrap(); std::fs::write(t.join("a-F_Cu.gbr"), "x").unwrap();
        assert_eq!(of_gerbers(&t), Some("hasl_lead_free")); std::fs::write(t.join("b.kicad_pcb"), pcb).unwrap(); assert_eq!(of_pcb(&t.join("b.kicad_pcb")), Some("enig"));
    }
    #[test] fn the_chosen_finish_wins_then_kicads_then_lead_free() {
        assert_eq!(resolve(Some("enig"), Some("hasl")), "enig"); assert_eq!(resolve(None, Some("hasl")), "hasl"); assert_eq!(resolve(None, None), "hasl_lead_free"); assert_eq!(resolve(Some(" "), None), "hasl_lead_free");
        assert_eq!(fill("pcb", &json!({"layers": 2}), None), Some(json!({"layers": 2, "finish": "hasl_lead_free"})), "never leaded by default");
        assert_eq!(fill("pcb", &json!({"layers": 2}), Some("enig")), Some(json!({"layers": 2, "finish": "enig"})));
        assert_eq!(fill("pcb", &json!({"finish": "osp"}), Some("enig")), None, "a chosen finish stays");
        assert_eq!(fill("pcb", &json!({"finish": "hasl"}), None), Some(json!({"finish": "hasl_lead_free"})), "an agent's plain hasl is lead-free");
        assert_eq!(fill("pcb", &json!({"finish": "hasl"}), Some("enig")), Some(json!({"finish": "hasl_lead_free"})));
        assert_eq!(fill("pcb", &json!({"finish": "hasl"}), Some("hasl")), None, "KiCad's HAL SnPb keeps it leaded");
        assert_eq!(fill("pcb", &Value::Null, None), Some(json!({"finish": "hasl_lead_free"})));
        assert_eq!(fill("aluminum", &json!({}), Some("enig")), Some(json!({"finish": "hasl_lead_free"})), "a metal-core board is HASL only");
        assert_eq!(fill("flex", &json!({}), Some("hasl")), None); assert_eq!(fill("3dp", &json!({}), None), None);
        assert_eq!(crate::settings::order::FINISH_DEFAULT, DEFAULT, "the card's default is this one");
    }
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
}
