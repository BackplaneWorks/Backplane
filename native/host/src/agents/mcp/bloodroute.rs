//! The tool `bloodroute` (Settings > Labs): a saved board routed by Bloodroute (kicad/bloodroute.rs) beside the bundled router.
//! It works on a copy in the hub's cache. KiCad's DRC judges the copy, and only a result that is no worse is written to the board, through
//! `kicad_edit`: one commit, the document's lock, the person's presence, the refill, the save and the check are all its own.
use super::{fail, sv, Agents};
use crate::files::kicad::{bloodroute as br, canonical as kc, embed, ipc, kedit};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Instant};

pub(super) const NAME: &str = "bloodroute";
/// What `harness_guide(kicad)` adds while the switch is on.
pub(in crate::agents) const GUIDE: &str = "8. Two routers. `kicad_edit {route: nets}` is the default: a few nets, one net at a time, blind, buried or micro vias. The experimental `bloodroute` tool (on in Settings > Labs) routes many open nets of a whole saved board at once, with differential pairs and matched lengths. Use it when the default leaves nets open or runs out of time. Place parts, set net classes and save first; begin with `dry_run: true`. It writes its result only when KiCad's DRC finds it no worse than the board before.\n\n";
const SECS: std::ops::RangeInclusive<u64> = 10..=900;
const DEFAULT_SECS: u64 = 120;

/// Agents have the tool while its switch is on and its program is built. Off, nothing of it is listed or answered.
pub(in crate::agents) async fn enabled(ag: &Agents) -> bool {
    br::supported() && ag.hub.setting(br::SETTING).await.as_deref() == Some("on") && br::ready(&ag.hub.cfg.home)
}

pub(super) fn definition() -> Value {
    json!({"name": NAME,
        "description": "Experimental (Labs). Route a saved KiCad board with Bloodroute, a whole-board autorouter. Backplane's own router (kicad_edit {route: nets}) stays the default: use that for a few nets, for blind, buried or micro vias, or when you need control over one route. Pick this one when many nets are open at once, when that router leaves nets open or runs out of time, or for differential pairs and length-matched buses on a whole board.\n\
It routes a copy, lets KiCad's DRC judge it, and writes the result as one kicad_edit commit only when there is no new kind of DRC error and no more unconnected items than before. Else the board stays as it is and the answer says why. Tracks on the board stay unless ripup is true.\n\
Limits: through vias only. Places nothing. Only some custom rules (.kicad_dru) guide it: the DRC catches the rest. ripup does not work on boards with tuning patterns. Save the board first, place every part and set net classes first. Start with dry_run on a board that matters. Afterwards read `open_nets` and `check`, and look at the board with viewer_render.",
        "inputSchema": {"type": "object", "additionalProperties": false, "required": ["path"], "properties": {
            "path": {"type": "string", "description": "Absolute path of the board (.kicad_pcb)."},
            "nets": {"type": "array", "items": {"type": "string"}, "minItems": 1, "description": "Only these nets, by name or with * and ?. Left out: every net."},
            "ripup": {"type": "boolean", "description": "true replaces the unlocked tracks and vias of the nets it routes. Default false: what is there stays, and only open connections are routed."},
            "time_s": {"type": "integer", "minimum": SECS.start(), "maximum": SECS.end(), "description": "About how long to look for a complete board (default 120). Dense boards need more."},
            "dry_run": {"type": "boolean", "description": "true answers with the numbers and changes nothing."},
            "plan": {"type": "object", "description": "Bloodroute's own plan, for what the board cannot say: {layers: {\"In1.Cu\": {...}}, nets: [{match, width_mm, skip, pair}], areas, length, cost: {via_mm}}. Unknown keys are refused by name."},
            "person_seen": {"type": "boolean", "description": "true repeats a call that was answered with what the person is doing in KiCad, once your change does not touch it."}}}})
}

fn ask(a: &Value, board_nets: &[String]) -> Result<br::Ask, String> {
    let nets = match &a["nets"] {
        Value::Null => None,
        v => {
            let want: Vec<&str> = v.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if want.is_empty() { return Err("nets is a list of net names, or left out for every net".into()) }
            if let Some(none) = want.iter().find(|p| !board_nets.iter().any(|n| kedit::net_match(p, n))) { return Err(format!("no net of this board matches `{none}`")) }
            Some(board_nets.iter().filter(|n| want.iter().any(|p| kedit::net_match(p, n))).cloned().collect())
        }
    };
    let secs = match &a["time_s"] { Value::Null => DEFAULT_SECS, v => v.as_u64().filter(|s| SECS.contains(s)).ok_or_else(|| format!("time_s is from {} to {}", SECS.start(), SECS.end()))? };
    if !a["plan"].is_null() && !a["plan"].is_object() { return Err("plan is an object".into()) }
    Ok(br::Ask { nets, ripup: a["ripup"] == true, secs, plan: a["plan"].clone() })
}

/// What keeps the result off the board; None: it may go there.
fn worse(before: &br::Drc, after: &br::Drc) -> Option<String> {
    let new = after.more_than(before);
    if !new.is_empty() { return Some(format!("KiCad's DRC finds new errors in the routed copy: {}", new.join(", "))) }
    (after.open > before.open).then(|| format!("the routed copy has more unconnected items than the board now ({} against {})", after.open, before.open))
}

pub(super) async fn call(ag: &Arc<Agents>, thread: &str, a: &Value) -> (bool, Value) {
    match route(ag, thread, a).await { Ok(r) => r, Err(why) => fail(&why) }
}

async fn route(ag: &Arc<Agents>, thread: &str, a: &Value) -> Result<(bool, Value), String> {
    // one at a time: a run takes several cores and up to 6 GB
    static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    if !enabled(ag).await { return Err("Bloodroute is off. The person turns it on in Settings > Labs".into()) }
    let path = sv(a, "path");
    if !crate::plat::fs::is_abs(path) || !path.ends_with(".kicad_pcb") { return Err("path must be the absolute path of a board (.kicad_pcb)".into()) }
    let pro = ipc::known_pro(path).await?;
    let (routed, dry) = (kc::route(path), a["dry_run"] == true);
    let unsaved = || embed::unsaved_update(&pro, |u| u).modified;
    const UNSAVED: &str = "The board has unsaved changes in KiCad, and Bloodroute reads the saved file. Save it first (kicad_edit {ops: [{refill: []}]} saves), or ask the person when the changes are theirs";
    if unsaved() { return Err(UNSAVED.into()) }
    if !dry {
        if a["person_seen"] != true { if let Some(p) = crate::files::kicad::coedit::person_now(&pro) { return Ok((false, json!({"error": kedit::person_first(&p), "person": p}))) } }
        ag.write_guard(thread, path).await?;
        // the board is this thread's from before it is read until the turn ends: nobody writes what the run does not know of
        let doc = kc::doc_of(&routed);
        if !doc.is_empty() && kc::split_worktree(&doc).is_none() && !crate::copy::on() { ag.doc_gate_take(thread, &doc).await? }
    }
    let _one = ONE.try_acquire().map_err(|_| "Bloodroute is routing another board on this computer. Try again when it is done")?;
    let read = |p: &str| crate::plat::read_file(p).map_err(|e| format!("cannot read {p}: {e}"));
    let board = read(&routed)?;
    let ask = ask(a, &br::nets(&board).ok_or("The board file is incomplete")?)?;
    if ask.ripup && br::has_patterns(&board) { return Err("This board has length-tuning patterns, which Bloodroute would replace with plain tracks. Leave ripup out, or route with kicad_edit {route: nets}".into()) }

    // the copies, in a folder of this run that goes with it, also when the agent hangs up
    let home = &ag.hub.cfg.home;
    let dir = br::Scratch::new(home.join("cache").join("bloodroute").join(super::hub_id("run", super::now_s(), ag.seq_n())))?;
    let at = |n: &str| dir.0.join(n);
    let put = |n: &str, b: &[u8]| std::fs::write(at(n), b).map_err(|e| format!("cannot write the copy: {e}"));
    put("board.kicad_pcb", &board)?;
    for x in ["kicad_pro", "kicad_dru"] {
        let from = Path::new(&routed).with_extension(x);
        if let Ok(b) = crate::plat::read_file(&from) { for n in ["board", "routed"] { put(&format!("{n}.{x}"), &b)? } }
    }
    let plan = br::plan_of(&ask, &br::nets(&board).unwrap_or_default());
    let t = Instant::now();
    let report = br::run(&br::program(home), &dir.0, &ask, &plan).await?;
    let seconds = (t.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let out = std::fs::read(at("routed.kicad_pcb")).map_err(|e| e.to_string())?;
    let change = br::change(&board, &out)?;
    let mut said = json!({"applied": false, "added": {"tracks": change.tracks, "vias": change.vias, "length_mm": (change.length * 100.0).round() / 100.0}, "removed": change.gone.len(), "seconds": seconds});
    let ops = change.ops();
    if ops.is_empty() { said["note"] = json!("Bloodroute changed nothing: no open connection it could route."); return Ok((true, said)) }

    // KiCad's word, never Bloodroute's own count: it takes some joints for made that KiCad does not
    let (before, after) = tokio::join!(br::drc(&ag.hub, &dir.0, "board"), br::drc(&ag.hub, &dir.0, "routed"));
    let (Some(before), Some(after)) = (before, after) else { return Err("KiCad could not check the routed copy, so it was not used. The board is unchanged".into()) };
    said["unconnected"] = json!({"before": before.open, "after": after.open});
    if after.open > 0 { said["open_nets"] = json!(after.open_nets.iter().take(40).collect::<Vec<_>>()) }
    let pairs = report["pairs"].as_array().map_or(0, Vec::len);
    if pairs > 0 { said["pairs"] = json!(pairs) }
    if let Some(why) = worse(&before, &after) { said["error"] = json!(format!("Not applied: {why}. The board is unchanged")); return Ok((false, said)) }
    if dry { said["note"] = json!("Dry run: the board is unchanged."); return Ok((true, said)) }

    if read(&routed)? != board { return Err("The board was changed while Bloodroute ran, so its result was not used. Call it again".into()) }
    if unsaved() { return Err(UNSAVED.into()) }
    let (ok, edit) = ag.tool_kicad_edit(thread, &json!({"path": path, "ops": ops, "message": "Route with Bloodroute", "person_seen": a["person_seen"] == true})).await;
    if !ok { let mut e = edit; e["route"] = said; return Ok((false, e)) }
    said["applied"] = json!(true);
    for k in ["saved", "not_saved", "refill_error", "check", "person", "shown", "warnings"] { if !edit[k].is_null() { said[k] = edit[k].clone() } }
    Ok((true, said))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn a_result_goes_to_the_board_only_when_nothing_is_worse() {
        let d = |clear: usize, open: usize| br::Drc { errors: [("clearance".to_string(), clear)].into(), open, open_nets: vec![] };
        assert!(worse(&d(3, 9), &d(3, 0)).is_none() && worse(&d(3, 1), &d(0, 1)).is_none());
        assert!(worse(&d(0, 9), &d(1, 0)).unwrap().contains("1 more clearance"));
        assert!(worse(&d(0, 0), &d(0, 2)).unwrap().contains("2 against 0"));
    }
    #[test] fn what_is_asked_is_checked_against_the_board() {
        let nets = ["/LED1", "/LED2", "GND"].map(String::from);
        let got = ask(&json!({"nets": ["/LED*"], "time_s": 30}), &nets).unwrap();
        assert_eq!((got.nets.unwrap(), got.ripup, got.secs), (vec!["/LED1".to_string(), "/LED2".into()], false, 30));
        for (bad, why) in [(json!({"nets": ["/X"]}), "no net"), (json!({"nets": []}), "list"), (json!({"time_s": 5}), "time_s"), (json!({"time_s": 901}), "time_s"), (json!({"plan": "x"}), "plan")] {
            assert!(ask(&bad, &nets).err().unwrap().contains(why), "{bad}");
        }
    }
}
