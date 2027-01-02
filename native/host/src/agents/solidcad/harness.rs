//! The decisions of the CAD harness, as pure functions with tests: which calls change the design (and so get a checkpoint first and a
//! digest after), how long each may take before the kernel counts as stalled, when the same failing call has been sent too often, what
//! the agent is told next (look at the model after it changed), and the compact summaries of parameters and mass properties.
use serde_json::{json, Map, Value};
use std::{path::{Path, PathBuf}, time::Duration};

/// Every tool of ours starts with this (the upstream tool `measure` is `solidcraft_measure`).
pub const PREFIX: &str = "solidcraft_";
/// Upstream tools an agent in Backplane does not get: they act on the person's app, not the design.
pub const HIDDEN: &[&str] = &["quit_app", "preferences", "agent_cursor", "crash_reports", "documents",
    "assistant_list", "assistant_read", "assistant_send", "assistant_stop", "assistant_reset", "assistant_wait"];
/// The harness's own tools.
pub const OWN: &[&str] = &["solidcraft_status", "solidcraft_checkpoint", "solidcraft_summary", "solidcraft_look", "solidcraft_call"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// reads the design: no checkpoint, may be asked again after a restart
    Read,
    /// changes the design: a checkpoint first, a digest after
    Edit,
    /// replaces the design in the session (open, new_design): a checkpoint first, the design's file is tracked after
    Replace,
    /// writes files and leaves the design as it is (save, export)
    Write,
    /// draws the design (screenshot, compare_picture): counts as a look
    Look,
    /// about a request, not the design (pending, cancel, running)
    Control,
    /// Session state changes must queue behind edits and must never be retried after restart.
    Session,
}

/// Commands run through `execute` that only read (prefixes; everything else through `execute` or `batch` counts as an edit).
const READ_COMMANDS: &[&str] = &["inspect.", "view.", "select.", "parameters.list", "parameters.users", "parameters.graph", "parameters.complete", "engine.describe", "engine.script_types", "document.list", "document.revision", "doc.recovery_list", "sketch.inspect", "render.status", "render.preflight", "measure."];

// Only these commands use a top-level output_path for an optional JSON or CSV report.
fn motion_report(id: &str) -> bool {
    matches!(id, "motion.motor_check" | "motion.simulate" | "motion.load_case")
}

pub fn class(tool: &str, args: &Value) -> Class {
    match tool {
        "version" | "find_commands" | "list_commands" | "describe_command" | "inspect_design" | "measure" | "body_topology" | "skill_reference" | "check_parameters" => Class::Read,
        "pending" | "cancel" | "running" => Class::Control,
        "conjure_mode" | "checkpoint" => Class::Session,
        "screenshot" | "compare_picture" | "capture_views" | "cross_section" => Class::Look,
        "save" | "export" | "finalize_part" => Class::Write,
        "open" | "new_design" => Class::Replace,
        "run_script" => Class::Edit, // even a dry run temporarily changes the active design
        "execute" | "call_command" => {
            let c = command(tool, args);
            let p = &args["params"];
            if matches!(c, "doc.open" | "doc.new" | "file.new" | "document.activate" | "doc.recover" | "file.revert_saved") { Class::Replace }
            else if motion_report(c) && !p["output_path"].is_null() { Class::Write }
            else if matches!(c, "file.export_parts" | "file.export_step" | "annotation.standard" | "drawing.template.import") && p["dry_run"] == true { Class::Read }
            else if c == "file.locks" { if p["prune_stale"] == true { Class::Write } else { Class::Read } }
            else if c == "assembly.propagate" { if p["dry_run"] == false { Class::Write } else { Class::Read } }
            else if (c == "inspect.parameter_variants" && !p["export"].is_null()) ||
                (c == "inspect.compare_picture" && !p["overlay"].is_null()) { Class::Write }
            // These reports return their contents unless a destination was supplied.
            else if matches!(c, "weld.export" | "weld.library.export" | "assembly.bom" | "sketch.export_dxf" | "sketch.export_svg" |
                "sheet.export_dxf" | "sheet.export_bend_table" | "frame.export_cope_dxf" | "motion.export" | "timeline.export_script" |
                "parameters.export" | "file.export_view_dxf" | "file.export_face_dxf" | "settings.profile.export") {
                if p["path"].as_str().is_some_and(|s| !s.trim().is_empty()) { Class::Write } else { Class::Read }
            }
            // Includes library mutations outside design undo and files with computed names.
            else if matches!(c, "file.export_parts" | "file.save" | "file.save_all" | "file.save_as" | "file.copy" | "file.move" |
                "file.trash" | "file.package" | "file.stl_to_step" | "file.send_to_app" | "file.send_to_slicer" | "file.open_in_easyprint" |
                "file.export" | "file.save_mesh" | "file.export_step" | "file.export_obj" | "file.export_stl" | "file.export_3mf" |
                "file.export_urdf" | "file.export_urdf_options" | "file.export_sdf" | "file.export_mjcf" | "form.blend.export" |
                "component.extract" | "component.save_part" | "component.split_all" | "motion.export_animation" | "render.export" |
                "drawing.export" | "drawing.print" | "drawing.save_file" | "drawing.template.save" | "drawing.template.import" |
                "library.create" | "library.export" | "library.entry.add" | "library.entry.copy" | "library.entry.edit" | "library.entry.remove" |
                "weld.library.set" | "weld.library.delete" | "weld.library.import") { Class::Write }
            else if c == "inspect.section" && (!p["save"].is_null() || !p["save_plane"].is_null()) { Class::Edit }
            else if c == "scan.mesh" && p["preview"] == true { Class::Read }
            else if matches!(c, "file.list" | "annotation.query" | "mesh.check" | "scan.mesh_source" | "frame.joint_plate.joints" |
                "weld.next" | "weld.previous" | "weld.part.library" | "weld.procedure.list" | "weld.procedure.check" |
                "weld.library.list" | "weld.library.check" | "plugin.own_grants") { Class::Read }
            else if matches!(c, "annotation.check.compare" | "annotation.datum_system.list" | "drawing.dimension.compare" |
                "motion.motor_check" | "timeline.inspect_pick" | "tolerance.study.evaluate" | "tolerance.study.simulate" |
                "canvas.check_dimensions" | "annotation.check.audit" | "annotation.graphics.read" | "measurement.list" | "frame.profile_file.inspect" | "annotation.zone.check") || READ_COMMANDS.iter().any(|p| c.starts_with(p)) { Class::Read } else { Class::Edit } }
        _ => Class::Edit, // batch, set_parameter, undo, redo, plugin tools: assume the design changes
    }
}

/// The command of a call that runs one, or the tool itself.
pub fn command<'a>(tool: &'a str, args: &'a Value) -> &'a str {
    match tool { "execute" => args["command"].as_str().unwrap_or(""), "call_command" => args["id"].as_str().unwrap_or(""), t => t }
}
/// Shows another tab and leaves the design that is open as it is, unsaved edits and all (SolidCraft gives every file its own tab).
pub fn switches_tab(tool: &str, args: &Value) -> bool { matches!(command(tool, args), "open" | "doc.open" | "document.activate") }
/// Opens a file by its path.
pub fn opens_file(tool: &str, args: &Value) -> bool { matches!(command(tool, args), "open" | "doc.open") }
/// Changes which tab SolidCraft's window has in front, by itself or somewhere in a batch or a script.
pub fn moves_window(tool: &str, args: &Value) -> bool {
    let named = |a: &str| ["document.activate", "doc.open", "file.new"].iter().any(|c| a.contains(&format!("\"{c}\"")) || a.contains(&format!("'{c}'")) || a.contains(&format!("\\\"{c}\\\"")));
    command(tool, args) == "document.activate" || (matches!(tool, "batch" | "run_script") && named(&args.to_string()))
}
/// In 0.78 the desktop keeps dirty tabs automatically. Older runtimes need explicit `new_tab`.
pub fn starts_design(tool: &str, args: &Value) -> bool { matches!(command(tool, args), "new_design" | "file.new") }
pub fn in_new_tab(tool: &str, mut args: Value) -> Value {
    if tool != "new_design" && !args["params"].is_object() { args["params"] = json!({}) }
    if tool == "new_design" { args["new_tab"] = json!(true) } else { args["params"]["new_tab"] = json!(true) }
    args
}
pub fn is_in_new_tab(tool: &str, args: &Value) -> bool { (if tool == "new_design" { &args["new_tab"] } else { &args["params"]["new_tab"] }) == true }
/// SolidCraft's own words for a request that goes on after its answer was given up on, or that kept another one from being sent.
pub fn goes_on(said: &str) -> bool { said.contains("still running in the app") }

/// A call that needs what the program remembers of this session: its undo steps, or an `edit.checkpoint`.
pub fn needs_history(tool: &str, args: &Value) -> Option<History> {
    let a = args.to_string(); let names = |c: &str| a.contains(&format!("\"{c}\""));
    if tool == "restore_checkpoint" || names("edit.restore_checkpoint") { return Some(History::Checkpoint) }
    (matches!(tool, "undo" | "redo") || names("edit.undo") || names("edit.redo")).then_some(History::Undo)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum History { Undo, Checkpoint }
/// Tools that say something of SolidCraft itself and touch no design.
pub fn about_program(tool: &str) -> bool { matches!(tool, "version" | "find_commands" | "list_commands" | "describe_command" | "skill_reference") }

/// How long a call may take before it counts as stuck. Opening a large STEP assembly and meshing a fine export are the slow ones.
pub fn budget(tool: &str, class: Class) -> Duration {
    Duration::from_secs(match (tool, class) {
        ("open", _) | ("export", _) | ("finalize_part", _) | ("batch", _) | ("execute" | "call_command", Class::Write) => 600,
        ("run_script", _) => 630, // timeout_ms can be 600000, then the server finishes the command and rolls back
        ("call_command", Class::Read) => 330, // render.status accepts wait_s up to 300
        ("pending", _) => 90, // it waits up to 60 s by itself
        (_, Class::Control) => 20,
        (_, Class::Read) => 120,
        (_, Class::Look) => 180,
        _ => 300,
    })
}

/// The same call failing again and again (the agent is stuck, not the kernel): counted by tool and arguments, reset by any success.
#[derive(Default, Debug)]
pub struct Repeats { last: String, n: u32 }
pub const REPEAT_LIMIT: u32 = 3;
impl Repeats {
    /// Records one outcome; Some(n) when this exact call has now failed `n` >= REPEAT_LIMIT times in a row.
    pub fn record(&mut self, tool: &str, args: &Value, ok: bool) -> Option<u32> {
        if ok { self.last.clear(); self.n = 0; return None }
        let key = format!("{tool}\n{args}");
        if key == self.last { self.n += 1 } else { self.last = key; self.n = 1 }
        (self.n >= REPEAT_LIMIT).then_some(self.n)
    }
}
pub fn repeat_advice(tool: &str, n: u32) -> String {
    format!("This exact {PREFIX}{tool} call has failed {n} times in a row: sending it again will not help. Read the error, check the command's parameters with {PREFIX}describe_command (or {PREFIX}skill_reference), inspect the design with {PREFIX}summary, or go back with {PREFIX}checkpoint {{action:\"restore\"}} and take another route.")
}

/// A path argument as the server needs it: absolute, a relative one from the project's design folder. `..` is left to the server's own
/// folder rules (it resolves before it compares).
pub fn abs_path(root: &Path, p: &str) -> String {
    let p = p.trim();
    if p.is_empty() || crate::plat::fs::is_abs(p) { return p.to_string() }
    if let Some(rest) = p.strip_prefix("~/") { if let Some(h) = std::env::var_os("HOME") { return PathBuf::from(h).join(rest).to_string_lossy().into_owned() } }
    root.join(p).to_string_lossy().into_owned()
}
/// `args` with its file arguments made absolute: the tool's own `path` / `reference`, and the `path` of an `execute` or `batch` step.
pub fn resolve_paths(root: &Path, tool: &str, args: &Value) -> Value {
    let mut a = args.clone();
    let fix = |o: &mut Map<String, Value>, k: &str| { if let Some(s) = o.get(k).and_then(Value::as_str) { let n = abs_path(root, s); o.insert(k.into(), Value::String(n)); } };
    let fix_params = |id: &str, params: &mut Value| {
        let Some(p) = params.as_object_mut() else { return };
        if matches!(id, "file.export_parts" | "component.split_all" | "file.locks") { fix(p, "folder") }
        if id == "file.stl_to_step" { fix(p, "input"); fix(p, "output") }
        if id == "file.send_to_app" { fix(p, "copy_to") }
        if id == "drawing.template.import" { fix(p, "file") }
        if id == "inspect.compare_picture" { fix(p, "overlay"); fix(p, "reference") }
        if id == "inspect.parameter_variants" {
            if let Some(paths) = p.get_mut("export").and_then(|e| e.get_mut("paths")).and_then(Value::as_array_mut) {
                for v in paths { if let Some(s) = v.as_str() { *v = json!(abs_path(root, s)) } }
            }
        }
        if matches!(id, "file.copy" | "file.move") { fix(p, "destination") }
        if motion_report(id) { fix(p, "output_path") }
        // Slide Edge chooses a movement mode. Sketch text names a baseline curve.
        if !matches!(id, "form.prototype.slide_edge" | "sketch.text" | "sketch.edit_text") { fix(p, "path") }
        if let Some(profile) = p.get_mut("profile_file").and_then(Value::as_object_mut) { fix(profile, "path") }
    };
    let Some(o) = a.as_object_mut() else { return a };
    match tool {
        "open" | "save" | "export" | "finalize_part" | "screenshot" => fix(o, "path"),
        "compare_picture" => fix(o, "reference"),
        "execute" | "call_command" => if let Some(p) = o.get_mut("params") { fix_params(command(tool, args), p) },
        "batch" => {
            fix(o, "path");
            if let Some(steps) = o.get_mut("commands").and_then(Value::as_array_mut) {
                for (step, (name, params)) in steps.iter_mut().zip(batch_tools(args)) {
                    let ptr = if matches!(step_name(step), "execute" | "call_command") { "/params/params" } else { "/params" };
                    if let Some(p) = step.pointer_mut(ptr) { fix_params(command(name, params), p) }
                }
            }
        }
        _ => {}
    }
    a
}

// A batch accepts a command ID under either key, or a tool with its own arguments in params.
fn step_name(step: &Value) -> &str {
    step.get("command").or_else(|| step.get("id")).and_then(Value::as_str).unwrap_or("")
}
/// The statically named outputs. The session also asks file.export_parts for its computed names.
pub fn written_paths(tool: &str, args: &Value) -> Vec<String> {
    let mut files = vec![];
    let mut add = |p: &Value| {
        if let Some(s) = p.as_str().filter(|s| !s.is_empty()) { files.push(s.to_owned()) }
    };
    match tool {
        "save" | "export" | "finalize_part" | "screenshot" => add(&args["path"]),
        "execute" | "call_command" if class(tool, args) == Class::Write => {
            let p = &args["params"];
            match command(tool, args) {
                "file.stl_to_step" => add(&p["output"]),
                "inspect.compare_picture" => add(&p["overlay"]),
                "inspect.parameter_variants" => for v in p["export"]["paths"].as_array().into_iter().flatten() { add(v) },
                "assembly.propagate" => {} // path is the source design, parents are computed
                "file.copy" => add(&p["destination"]),
                "file.move" => { add(&p["path"]); add(&p["destination"]); }
                "weld.library.import" | "weld.library.set" | "weld.library.delete" => {} // profile, not the input file
                id if motion_report(id) => add(&p["output_path"]),
                _ => add(&p["path"]),
            }
        }
        "batch" => for (name, params) in batch_tools(args) { files.extend(written_paths(name, params)) },
        _ => {}
    }
    files
}

/// Use the same guards as direct calls, including tools wrapped by a batch step.
pub fn batch_tools(args: &Value) -> impl Iterator<Item = (&str, &Value)> {
    args["commands"].as_array().into_iter().flatten().map(|step| {
        match step_name(step) {
            name @ ("save" | "export" | "screenshot" | "finalize_part" | "execute" | "call_command") => (name, &step["params"]),
            _ if step.get("command").is_some() => ("execute", step),
            _ => ("call_command", step),
        }
    })
}
/// Whether a call writes a file whatever its path (a save with none writes the design's own file).
pub fn writes_files(tool: &str, args: &Value) -> bool {
    // SolidCraft allows file commands in a script unless dry_run is explicitly true.
    (tool == "run_script" && args["dry_run"] != true) || class(tool, args) == Class::Write
        || (tool == "screenshot" && !args["path"].is_null())
        || tool == "batch" && batch_tools(args).any(|(name, p)| writes_files(name, p))
}

/// What `inspect_design` and `measure {summary}` say, boiled down: the block every edit's answer carries, so the agent sees what its
/// change did without a second call.
pub fn digest(inspect: Option<&Value>, measure: Option<&Value>) -> Value {
    let mut d = Map::new();
    if let Some(i) = inspect {
        if let Some(p) = i.get("path").and_then(Value::as_str) { d.insert("file".into(), json!(p)); }
        d.insert("unsaved".into(), json!(i.get("dirty").and_then(Value::as_bool).unwrap_or(false)));
        let tl = i.get("timeline").and_then(Value::as_array).cloned().unwrap_or_default();
        d.insert("features".into(), json!(tl.len()));
        let bad: Vec<Value> = tl.iter().filter(|f| f.get("error").map_or(false, |e| !e.is_null()) || f.get("warning").map_or(false, |e| !e.is_null()))
            .map(|f| json!({"feature": f.get("name").cloned().unwrap_or(Value::Null), "error": f.get("error").cloned().unwrap_or(Value::Null), "warning": f.get("warning").cloned().unwrap_or(Value::Null)})).collect();
        if !bad.is_empty() { d.insert("failing".into(), Value::Array(bad)); }
    }
    if let Some(m) = measure {
        d.insert("bodies".into(), m.get("body_count").cloned().unwrap_or(json!(0)));
        if let Some(v) = m.pointer("/total/volume_mm3").and_then(Value::as_f64) { d.insert("volume_mm3".into(), json!(round(v, 3))); }
        if let Some(b) = bbox_of(m) { d.insert("bbox".into(), b); }
        let open = m.get("bodies").and_then(Value::as_array).map_or(0, |a| a.iter().filter(|b| b.get("closed").and_then(Value::as_bool) == Some(false)).count());
        if open > 0 { d.insert("open_bodies".into(), json!(open)); }
    }
    Value::Object(d)
}
fn round(v: f64, places: i32) -> f64 { let k = 10f64.powi(places); let r = (v * k).round() / k; if r == 0.0 { 0.0 } else { r } }
/// The box round every measured body: {min, max, size}.
fn bbox_of(m: &Value) -> Option<Value> {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]); let mut any = false;
    for b in m.get("bodies")?.as_array()? {
        let (Some(mn), Some(mx)) = (b.pointer("/bbox/min").and_then(Value::as_array), b.pointer("/bbox/max").and_then(Value::as_array)) else { continue };
        if mn.len() != 3 || mx.len() != 3 { continue }
        for i in 0..3 { let (a, z) = (mn[i].as_f64()?, mx[i].as_f64()?); lo[i] = lo[i].min(a); hi[i] = hi[i].max(z); } any = true;
    }
    if !any { return None }
    let r = |a: [f64; 3]| [round(a[0], 3), round(a[1], 3), round(a[2], 3)];
    Some(json!({"min": r(lo), "max": r(hi), "size": r([hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]])}))
}

/// `solidcraft_summary`: the parameters that drive the design, its features (the failing ones named), and each body's mass properties.
pub fn summary(inspect: &Value, measure: &Value) -> Value {
    let params: Vec<Value> = inspect.get("params").and_then(Value::as_array).map(|a| a.iter().map(|p| {
        let mut o = json!({"name": p["name"], "expression": p["expression"], "value": p["value"], "unit": p["unit"]});
        if p.get("comment").and_then(Value::as_str).map_or(false, |c| !c.is_empty()) { o["comment"] = p["comment"].clone() }
        if p.get("error").map_or(false, |e| !e.is_null()) { o["error"] = p["error"].clone() }
        o }).collect()).unwrap_or_default();
    let features: Vec<Value> = inspect.get("timeline").and_then(Value::as_array).cloned().unwrap_or_default();
    let bodies: Vec<Value> = measure.get("bodies").and_then(Value::as_array).map(|a| a.iter().map(|b| {
        let mut o = Map::new();
        for k in ["name", "closed", "material", "bbox"] { if let Some(v) = b.get(k) { o.insert(k.into(), v.clone()); } }
        for (k, places) in [("volume_mm3", 3), ("area_mm2", 3), ("mass_g", 4), ("density_g_cm3", 4)] { if let Some(v) = b.get(k).and_then(Value::as_f64) { o.insert(k.into(), json!(round(v, places))); } }
        if let Some(c) = b.get("center_of_mass").and_then(Value::as_array) { o.insert("center_of_mass".into(), Value::Array(c.iter().map(|x| json!(round(x.as_f64().unwrap_or(0.0), 3))).collect())); }
        Value::Object(o) }).collect()).unwrap_or_default();
    let mut total = Map::new();
    for (k, places) in [("volume_mm3", 3), ("area_mm2", 3), ("mass_g", 4)] { if let Some(v) = measure.pointer(&format!("/total/{k}")).and_then(Value::as_f64) { total.insert(k.into(), json!(round(v, places))); } }
    if let Some(b) = bbox_of(measure) { total.insert("bbox".into(), b); }
    json!({
        "file": inspect.get("path").cloned().unwrap_or(Value::Null), "name": inspect.get("name").cloned().unwrap_or(Value::Null),
        "unsaved": inspect.get("dirty").and_then(Value::as_bool).unwrap_or(false), "units": inspect.get("units").cloned().unwrap_or(json!("mm")),
        "parameters": params, "features": features, "bodies": bodies, "total": Value::Object(total),
    })
}

/// How many edits may pile up before the answer says to look at the model.
pub const LOOK_AFTER: u32 = 1;
/// What to do next, after an edit that went through: the model → render → inspect loop, said once it is due.
pub fn next_hint(edits_since_look: u32, digest: &Value, has_file: bool) -> String {
    let mut s = Vec::new();
    if digest.get("failing").is_some() { s.push(format!("A feature fails: fix it before building on it (execute timeline.edit, or {PREFIX}checkpoint restore).")) }
    if digest.get("open_bodies").is_some() { s.push("A body is open (not a closed solid): it has no volume and will not print or export as a solid.".to_string()) }
    if edits_since_look >= LOOK_AFTER { s.push(format!("The geometry changed {edits_since_look} time(s) since you last saw it: call {PREFIX}look and check the picture against the intent before the next stage.")) }
    if !has_file { s.push(format!("This design has no file yet: {PREFIX}save {{path:\"mech/<name>.sc\"}} keeps it (and lets Backplane restore it if the kernel stalls).")) }
    s.join(" ")
}

/// A tool definition as agents see it: prefixed, its description capped (the bundled skill and `solidcraft_skill_reference` hold the long form).
pub const DESC_MAX: usize = 1400;
const DOCUMENT_LONG: &str = "Target open tab by `document_id`, `tab_id`, file path, or title (default: the active tab)";
pub fn listed(def: &Value) -> Option<Value> {
    let name = def.get("name").and_then(Value::as_str)?;
    if HIDDEN.contains(&name) || name.contains('.') { return None } // (a plugin's `<plugin>.<entry>` goes through solidcraft_call)
    let mut d = def.clone();
    // The engine's session checkpoint and Backplane's on-disk checkpoints have different lifetimes.
    d["name"] = if name == "checkpoint" { json!("solidcraft_session_checkpoint") } else { json!(format!("{PREFIX}{name}")) };
    if let Some(desc) = def.get("description").and_then(Value::as_str) {
        if desc.len() > DESC_MAX { let cut = (0..=DESC_MAX).rev().find(|i| desc.is_char_boundary(*i)).unwrap_or(0); d["description"] = json!(format!("{}… (more: {PREFIX}skill_reference)", &desc[..cut])); }
    }
    if let Some(o) = d.as_object_mut() { o.remove("title"); o.remove("outputSchema"); }
    // Upstream repeats this on most tools; every list an agent loads carries each copy.
    if let Some(t) = d.pointer_mut("/inputSchema/properties/document/description") {
        if t == DOCUMENT_LONG { *t = json!("open tab: `document_id`, `tab_id`, path or title (default: active)") }
    }
    if active_design_only(name) {
        // A document override could mutate another tab behind the dirty check and checkpoint.
        if let Some(p) = d["inputSchema"]["properties"].as_object_mut() { p.remove("document"); }
    }
    if matches!(class(name, &json!({})), Class::Read | Class::Look) && d.get("annotations").is_none() {
        d["annotations"] = json!({"readOnlyHint": true, "destructiveHint": false});
    }
    // every learned tool takes `design` (the project file it acts on; the harness opens it first and strips it), except the ones that
    // name a file themselves
    if !matches!(name, "open" | "new" | "import") {
        if d["inputSchema"].get("properties").is_none() { d["inputSchema"]["properties"] = json!({}); }
        if d["inputSchema"]["properties"].get("design").is_none() { d["inputSchema"]["properties"]["design"] = super::design_prop(); }
    }
    Some(d)
}
/// The upstream name of one of our tool names, None for the harness's own.
pub fn upstream(name: &str) -> Option<&str> {
    if OWN.contains(&name) { return None }
    match name.strip_prefix(PREFIX)? {
        "session_checkpoint" => Some("checkpoint"),
        tool => Some(tool),
    }
}

pub fn active_design_only(tool: &str) -> bool {
    matches!(tool, "new_design" | "run_script" | "checkpoint" | "restore_checkpoint" | "finalize_part" | "capture_views" | "cross_section")
}

/// Whether a project folder gets the CAD tools up front: it holds CAD files or a `mech` folder, or nothing of KiCad or Altium yet (a new
/// project, where the first request may be "model a part"), or SolidCraft is open on it.
pub fn wanted(has_cad_files: bool, has_mech_dir: bool, has_board_files: bool, pane_open: bool) -> bool { has_cad_files || has_mech_dir || pane_open || !has_board_files }

/// Checkpoints kept per design, oldest dropped first.
pub const KEEP: usize = 24;
/// The checkpoint ids to delete when `ids` (ascending) grows past KEEP.
pub fn prune(ids: &[u64]) -> Vec<u64> { if ids.len() > KEEP { ids[..ids.len() - KEEP].to_vec() } else { vec![] } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solidcraft_080_distinguishes_previews_and_queries_from_edits() {
        for id in ["file.list", "mesh.check", "annotation.query", "scan.mesh_source", "frame.joint_plate.joints",
            "weld.library.check", "weld.part.library", "weld.procedure.list", "weld.export", "weld.library.export"] {
            assert_eq!(class("execute", &json!({"command":id})), Class::Read, "{id}");
            assert_eq!(class("call_command", &json!({"id":id})), Class::Read, "{id}");
        }
        for (id, flag) in [("scan.mesh","preview"), ("annotation.standard","dry_run")] {
            let mut a = json!({"id":id,"params":{}});
            assert_eq!(class("call_command", &a), Class::Edit);
            a["params"][flag] = json!(true);
            assert_eq!(class("call_command", &a), Class::Read);
        }
        assert_eq!(class("execute", &json!({"command":"inspect.section","params":{"save":"A","save_plane":1}})), Class::Edit);
        let slide = json!({"id":"form.prototype.slide_edge","params":{"path":"straight"}});
        assert_eq!(resolve_paths(Path::new("/project"), "call_command", &slide), slide);
    }

    #[test]
    fn solidcraft_080_file_operations_guard_the_paths_they_change() {
        let root = Path::new("/project");
        for id in ["weld.library.export", "weld.export", "file.export_step", "file.export_obj", "file.export_stl", "file.export_3mf", "assembly.bom",
            "file.trash", "file.package", "drawing.save_file", "drawing.template.save", "drawing.export", "library.export",
            "file.export_urdf", "file.export_mjcf", "sketch.export_svg", "sheet.export_dxf", "component.save_part", "render.export"] {
            let a = json!({"id":id,"params":{"path":"mech/out"}});
            for (tool, args) in [("call_command",a.clone()), ("batch",json!({"commands":[a]})),
                ("batch",json!({"commands":[{"command":"call_command","params":a}]}))] {
                let resolved = resolve_paths(root, tool, &args);
                assert!(writes_files(tool, &resolved), "{id}");
                assert_eq!(written_paths(tool, &resolved), [abs_path(root, "mech/out")], "{id}");
            }
        }
        let steps = json!({"commands":[
            {"command":"file.copy","params":{"path":"input.sc","destination":"parts/a.sc","create_folders":true}},
            {"command":"file.move","params":{"path":"b.sc","destination":"parts/b.sc"}},
            {"command":"weld.library.import","params":{"path":"library.json"}}
        ]});
        let resolved = resolve_paths(root, "batch", &steps);
        assert_eq!(resolved["commands"][0]["params"]["path"], abs_path(root, "input.sc"));
        assert_eq!(resolved["commands"][0]["params"]["create_folders"], true);
        assert_eq!(written_paths("batch", &resolved), ["parts/a.sc","b.sc","parts/b.sc"].map(|p| abs_path(root, p)));
        for id in ["weld.library.set", "weld.library.import", "weld.library.delete"] {
            assert!(writes_files("execute", &json!({"command":id})));
        }
    }

    #[test]
    fn sketch_text_baselines_survive_direct_and_batched_calls() {
        for id in ["sketch.text", "sketch.edit_text"] {
            let params = json!({"path":"curve42"});
            let a = json!({"command":id,"params":params});
            let b = json!({"id":id,"params":params});
            let batch = json!({"commands":[a,b,{"command":"execute","params":a},{"command":"call_command","params":b}]});
            for (tool, args) in [("execute",a), ("call_command",b), ("batch",batch)] {
                assert_eq!(resolve_paths(Path::new("/project"), tool, &args), args);
            }
        }
    }

    #[test]
    fn guard_nonstandard_output_fields() {
        let root = Path::new("/project");
        let batch = json!({"commands":[
            {"command":"file.stl_to_step","params":{"input":"a.stl","output":"a.step"}},
            {"command":"inspect.parameter_variants","params":{"export":{"paths":["b.stl","b.3mf"]}}},
            {"command":"inspect.compare_picture","params":{"overlay":"diff.png"}}
        ]});
        let a = resolve_paths(root, "batch", &batch);
        assert_eq!(written_paths("batch", &a), ["a.step","b.stl","b.3mf","diff.png"].map(|p| abs_path(root,p)));
        assert!(batch_tools(&a).all(|(name, step)| writes_files(name, step)));
        assert!(!writes_files("execute", &json!({"command":"file.locks"})));
        assert!(writes_files("execute", &json!({"command":"file.locks","params":{"prune_stale":true}})));
    }

    #[test]
    fn motion_outputs_are_guarded_in_direct_calls_and_batches() {
        let root = Path::new("/project");
        for id in ["motion.motor_check", "motion.simulate", "motion.load_case"] {
            let params = json!({"output_path":"mech/result.csv"});
            let step = json!({"command":id,"params":params});
            for (tool, args) in [("call_command", json!({"id":id,"params":params})),
                                 ("execute", step.clone()), ("batch", json!({"commands":[step]}))] {
                let a = resolve_paths(root, tool, &args);
                if tool != "batch" { assert_eq!(class(tool, &a), Class::Write); }
                assert!(writes_files(tool, &a));
                assert_eq!(written_paths(tool, &a), vec![abs_path(root, "mech/result.csv")]);
            }
        }
        let check = json!({"id":"motion.motor_check","params":{"output_path":null}});
        assert_eq!(class("call_command", &check), Class::Read);
        assert!(!writes_files("call_command", &check));
        assert!(written_paths("call_command", &check).is_empty());
    }

    #[test]
    fn solidcraft_079_queries_do_not_checkpoint_or_autosave() {
        for id in ["annotation.check.compare", "annotation.datum_system.list", "drawing.dimension.compare",
            "inspect.section.curves", "motion.motor_check", "timeline.inspect_pick", "tolerance.study.evaluate", "tolerance.study.simulate"] {
            assert_eq!(class("execute", &json!({"command":id})), Class::Read, "{id}");
            assert_eq!(class("call_command", &json!({"id":id})), Class::Read, "{id}");
        }
        for id in ["browser.name_order", "route.guide"] {
            assert_eq!(class("execute", &json!({"command":id})), Class::Edit, "{id}");
        }
    }
    #[test]
    fn relative_paths_are_from_the_design_folder() {
        use crate::plat::tmp::sl;
        let root = Path::new("/home/user/proj");
        assert_eq!(sl(abs_path(root, "mech/a.sc")), "/home/user/proj/mech/a.sc");
        assert_eq!(abs_path(root, "/tmp/a.sc"), "/tmp/a.sc");
        assert_eq!(abs_path(root, ""), "");
        let a = resolve_paths(root, "batch", &json!({"commands":[{"command":"file.save_as","params":{"path":"mech/b.sc"}},{"command":"solid.box","params":{"length":1}}]}));
        assert_eq!(sl(a["commands"][0]["params"]["path"].as_str().unwrap()), "/home/user/proj/mech/b.sc");
        assert_eq!(sl(resolve_paths(root, "compare_picture", &json!({"reference":"ref.png"}))["reference"].as_str().unwrap()), "/home/user/proj/ref.png");
        assert_eq!(resolve_paths(root, "measure", &json!({"path":"x"}))["path"], "x", "only the tools that take files");
        assert_eq!(written_paths("export", &json!({"path":"/p/a.step"})), vec!["/p/a.step"]);
        assert_eq!(written_paths("execute", &json!({"command":"file.save_as","params":{"path":"/p/a.sc"}})), vec!["/p/a.sc"]);
        assert!(written_paths("execute", &json!({"command":"solid.box","params":{"path":"/p/a.sc"}})).is_empty());
        let b = json!({"commands":[{"command":"solid.box","params":{"length":1}},{"command":"file.save_as","params":{"path":"/p/b.sc"}},{"command":"export","params":{"path":"/p/b.step"}},{"command":"save","params":{}}]});
        assert_eq!(written_paths("batch", &b), vec!["/p/b.sc", "/p/b.step"], "a batch's writing steps are snapshotted too");
        assert!(writes_files("batch", &b) && writes_files("save", &json!({})) && !writes_files("batch", &json!({"commands":[{"command":"solid.box","params":{}}]})) && !writes_files("measure", &json!({})));
    }

    #[test]
    fn parts_export_uses_project_folders_and_preview_is_read_only() {
        let root = Path::new("/project");
        for (tool, args) in [
            ("execute", json!({"command":"file.export_parts","params":{"folder":"parts"}})),
            ("call_command", json!({"id":"file.export_parts","params":{"folder":"parts"}})),
        ] {
            let mut resolved = resolve_paths(root, tool, &args);
            assert_eq!(resolved["params"]["folder"], abs_path(root, "parts"));
            assert!(writes_files(tool, &resolved));
            resolved["params"]["dry_run"] = json!(true);
            assert_eq!(class(tool, &resolved), Class::Read);
            assert!(!writes_files(tool, &resolved));
        }
        let batch = json!({"commands":[{"command":"file.export_parts","params":{"folder":"parts"}}]});
        assert!(writes_files("batch", &batch));
        assert_eq!(resolve_paths(root, "batch", &batch)["commands"][0]["params"]["folder"], abs_path(root, "parts"));
    }

    #[test]
    fn frame_profiles_resolve_from_the_project_and_inspections_are_reads() {
        let root = Path::new("/project");
        let step = json!({"id":"frame.member","params":{"profile_file":{"path":"rail.dxf"}}});
        let direct = resolve_paths(root, "call_command", &step);
        let batch = resolve_paths(root, "batch", &json!({"commands":[step]}));
        assert_eq!(direct["params"]["profile_file"]["path"], abs_path(root, "rail.dxf"));
        assert_eq!(batch["commands"][0], direct);
        for id in ["frame.profile_file.inspect", "annotation.zone.check", "annotation.check.audit", "annotation.graphics.read", "canvas.check_dimensions", "measurement.list", "inspect.undercuts", "inspect.value_at"] {
            assert_eq!(class("call_command", &json!({"id":id})), Class::Read);
        }
        assert_eq!(class("call_command", &json!({"id":"form.revolve"})), Class::Edit);
    }

    #[test]
    fn a_new_design_can_be_given_its_own_tab() {
        let def = listed(&json!({"name":"new_design","inputSchema":{"properties":{"document":{},"new_tab":{}}}})).unwrap();
        let props = &def["inputSchema"]["properties"];
        assert!(props.get("document").is_none() && props["new_tab"].is_object());
        for (tool, a) in [("new_design", json!({"name":"x"})), ("execute", json!({"command":"file.new"})), ("call_command", json!({"id":"file.new","params":{"name":"x"}}))] {
            assert!(starts_design(tool, &a) && class(tool, &a) == Class::Replace && !is_in_new_tab(tool, &a), "{tool}");
            assert!(is_in_new_tab(tool, &in_new_tab(tool, a)), "{tool}");
        }
        assert!(switches_tab("open", &json!({})) && switches_tab("execute", &json!({"command":"document.activate"})) && !switches_tab("execute", &json!({"command":"file.revert_saved"})));
        assert_eq!(class("execute", &json!({"command":"document.revision"})), Class::Read);
    }

    #[test]
    fn conjure_tools_use_their_own_session_and_export_guards() {
        let d = listed(&json!({"name":"checkpoint","inputSchema":{"properties":{"name":{},"document":{}}}})).unwrap();
        let long = listed(&json!({"name":"measure","inputSchema":{"properties":{"document":{"description":DOCUMENT_LONG}}}})).unwrap();
        assert!(long["inputSchema"]["properties"]["document"]["description"].as_str().unwrap().len() < 80);
        let own = listed(&json!({"name":"export","inputSchema":{"properties":{"document":{"description":"its own words"},"path":{}}}})).unwrap();
        assert_eq!(own["inputSchema"]["properties"]["document"]["description"], "its own words");
        assert!(listed(&json!({"name":"version","inputSchema":{"properties":{}}})).unwrap()["inputSchema"]["properties"].get("document").is_none());
        assert_eq!(d["name"], "solidcraft_session_checkpoint");
        assert!(d["inputSchema"]["properties"].get("document").is_none());
        assert_eq!(upstream(d["name"].as_str().unwrap()), Some("checkpoint"));
        assert_eq!(upstream("solidcraft_checkpoint"), None);
        let args = json!({"name":"base"});
        assert_eq!(needs_history("restore_checkpoint", &args), Some(History::Checkpoint));
        assert_eq!(class("restore_checkpoint", &args), Class::Edit);
        assert_eq!(class("checkpoint", &args), Class::Session);
        assert_eq!(class("capture_views", &args), Class::Look);
        assert_eq!(class("cross_section", &args), Class::Look);
        let export = resolve_paths(Path::new("/p"), "finalize_part", &json!({"path":"a.step"}));
        assert!(writes_files("finalize_part", &export));
        assert_eq!(crate::plat::tmp::sl(&written_paths("finalize_part", &export)[0]), "/p/a.step");
        assert!(budget("call_command", Class::Read).as_secs() > 300);
    }

    #[test]
    fn code_mode_has_edit_guards_and_no_document_override() {
        let dry = json!({"dry_run":true});
        assert_eq!(class("run_script", &dry), Class::Edit);
        assert!(!writes_files("run_script", &dry));
        assert!(writes_files("run_script", &json!({})));
        assert!(budget("run_script", Class::Edit).as_secs() > 600);
        assert_eq!(class("call_command", &json!({"id":"engine.script_types"})), Class::Read);
        let d = listed(&json!({"name":"run_script","inputSchema":{"properties":{"source":{},"document":{},"rollback_on_read_error":{"type":"boolean"}}}})).unwrap();
        assert_eq!(d["name"], "solidcraft_run_script");
        let p = &d["inputSchema"]["properties"];
        assert_eq!(p["rollback_on_read_error"]["type"], "boolean");
        assert!(p["source"].is_object() && p["design"].is_object() && p.get("document").is_none());
    }

}
