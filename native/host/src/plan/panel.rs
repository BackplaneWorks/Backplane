//! The Plan management panel (docs/MANAGEMENT.md, docs/floorplanner.md): per layer the plan's corridors and plane regions with their
//! state, net count, routing progress and reference plane, and what awaits the person's approval. Published as info `mgmt.plan.<digest>`
//! for the desktop and the phones; its buttons are `plan.approve` (an item, a layer, all: the person's), `plan.stop`, `plan.focus` (the
//! item's nets and parts selected and zoomed in KiCad). The plan comes from the open KiCad (its live plan, derived data and progress) and,
//! without it, from the saved `<board>.kicad_plan`. Pure `data`, tested.
use crate::{files::kicad::mgmt, hub::Hub};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};

pub struct PlanPanel;
impl mgmt::Panel for PlanPanel {
    fn id(&self) -> &'static str { "plan" }
    fn label(&self) -> &'static str { "Plan" }
    fn watch(&self, hub: &Arc<Hub>, project: &str) { let (h, p) = (hub.clone(), project.to_string()); tokio::spawn(async move { publish(&h, &p).await; }); }
}
fn st<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }

/// An item's state as the panel draws it: proposed, edited (by the person, not yet judged), approved, routing (with %), routed, verified,
/// rejected, failed, or blocked (problems the plan's audit or DRC found).
pub fn state(item: &Value, derived: &Value) -> &'static str {
    let problems = derived["problems"].as_array().map_or(0, Vec::len) + derived["problem_count"].as_u64().unwrap_or(0) as usize;
    match st(item, "status") {
        _ if problems > 0 && !matches!(st(item, "status"), "rejected") => "blocked",
        "proposed" if item["edited"] == true => "edited",
        "proposed" => "proposed", "approved" => "approved", "routing" => "routing", "routed" => "routed", "verified" => "verified", "rejected" => "rejected", "failed" => "failed",
        _ => "proposed",
    }
}
/// Human-readable label for an item state.
pub fn state_label(st_val: &str, routed: Option<u64>, total: Option<u64>, problems: usize) -> String {
    match st_val {
        "proposed" => "Proposed".into(),
        "edited" => "Edited".into(),
        "approved" => "Approved".into(),
        "routing" => match (routed, total) {
            (Some(r), Some(t)) if t > 0 => format!("Routing {r}/{t}"),
            _ => "Routing".into(),
        },
        "routed" => "Routed".into(),
        "verified" => "Verified".into(),
        "blocked" => if problems == 1 { "Blocked (1 issue)".into() } else if problems > 1 { format!("Blocked ({problems} issues)") } else { "Blocked".into() },
        "failed" => "Failed".into(),
        "rejected" => "Rejected".into(),
        _ => "Proposed".into(),
    }
}

fn item_notes(plan: &Value, id: &str) -> Vec<String> {
    plan["notes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| st(n, "target") == id)
        .filter_map(|n| n["text"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
        .rev()
        .take(2)
        .collect()
}

fn corridor_why(from: &[String], to: &[String], nets: usize, width: Option<f64>, impedance: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !from.is_empty() && !to.is_empty() {
        let f = from.iter().take(2).cloned().collect::<Vec<_>>().join(",");
        let t = to.iter().take(2).cloned().collect::<Vec<_>>().join(",");
        parts.push(format!("{f} → {t}"));
    } else if !from.is_empty() {
        parts.push(from.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    }
    if nets > 0 {
        parts.push(if nets == 1 { "1 net".into() } else { format!("{nets} nets") });
    }
    if let Some(w) = width {
        parts.push(format!("{w:.2}mm"));
    }
    if let Some(z) = impedance.filter(|x| !x.is_empty()) {
        parts.push(z.to_string());
    }
    parts.join(" · ")
}

fn plane_why(reference: Option<&str>, priority: Option<u64>) -> String {
    let mut parts = vec!["Power zone".to_string()];
    if let Some(r) = reference.filter(|x| !x.is_empty()) {
        parts.push(format!("ref {r}"));
    }
    if let Some(p) = priority {
        parts.push(format!("P{p}"));
    }
    parts.join(" · ")
}

/// Pure host-computed workflow guide so every client (GPUI, Web, iOS, Android) shows the exact same
/// 4-stage pipeline position, who acts next, plain-English explanation, and primary CTA.
pub fn build_guide(d: &Value) -> Value {
    let on = d["on"] == true;
    let live = d["live"] == true;
    let seed = d["seed"] == true;
    let paused = d["paused"] == true;
    let empty = d["empty"] == true;
    let total = d["total"].as_u64().unwrap_or(0);
    let awaiting = d["awaiting"].as_u64().unwrap_or(0);
    let approved = d["approved"].as_u64().unwrap_or(0);
    let blocked = d["blocked"].as_u64().unwrap_or(0);
    let routing = d["routing"] == true;
    let done = d["done"].as_u64().unwrap_or(0);
    let verified = d["verified"].as_u64().unwrap_or(0);
    let rejected = d["rejected"].as_u64().unwrap_or(0);
    let status = st(d, "status");
    let has_asks = d["asks"].as_array().is_some_and(|a| !a.is_empty());

    let mut proposed_n = 0u64;
    let mut edited_n = 0u64;
    let mut failed_n = 0u64;
    let mut blocker_item = Value::Null;
    let mut flat_items: Vec<(u64, usize, String, &Value)> = Vec::new();

    for l in d["layers"].as_array().into_iter().flatten() {
        let layer_title = l["title"].as_str().filter(|s| !s.is_empty()).unwrap_or_else(|| st(l, "layer")).to_string();
        for it in l["items"].as_array().into_iter().flatten() {
            let ist = st(it, "state");
            match ist {
                "proposed" => proposed_n += 1,
                "edited" => edited_n += 1,
                "failed" => failed_n += 1,
                _ => {}
            }
            if matches!(ist, "blocked" | "failed") && blocker_item.is_null() {
                blocker_item = json!({
                    "id": it["id"],
                    "name": it["name"],
                    "layer": layer_title,
                    "state": ist,
                    "problem_text": it["problem_text"].as_str().unwrap_or("")
                });
            }
            let ord = it["order"].as_u64().unwrap_or(u64::MAX);
            let seq = flat_items.len();
            flat_items.push((ord, seq, layer_title.clone(), it));
        }
    }
    flat_items.sort_by_key(|(ord, seq, _, _)| (*ord, *seq));
    let mut active_item = Value::Null;
    for (idx, (_, _, layer_title, it)) in flat_items.iter().enumerate() {
        if st(it, "state") == "routing" {
            let step_num = (idx + 1) as u64;
            active_item = json!({
                "id": it["id"],
                "name": it["name"],
                "layer": layer_title,
                "routed": it["routed"].as_u64().unwrap_or(0),
                "total": it["total"].as_u64().unwrap_or(0),
                "step": step_num,
                "steps": total.max(step_num),
                "why": it["why"].as_str().unwrap_or("")
            });
            break;
        }
    }

    let mode_note = if !on && !empty {
        "Plan before routing is off — agents won't wait for approval unless you turn it on."
    } else {
        ""
    };
    let routes_word = |n: u64| if n == 1 { "route" } else { "routes" };

    let (stage, phase, actor, headline, detail, primary_action, primary_label, primary_hint, badge_label, badge_tone): (u8, &str, &str, String, String, &str, String, String, &str, &str) =
        if !on && empty && !seed {
            (
                0,
                "off",
                "you",
                "Plan before routing is off".into(),
                "Agents route directly as asked. Turn on for boards with 4+ copper layers or more than 60 nets to review corridors and power zones before copper is placed.".into(),
                "enable",
                "Turn on Plan before routing".into(),
                "Requires agents to propose a routing plan and wait for your approval before routing copper".into(),
                "Off",
                "dim",
            )
        } else if empty && !seed {
            (
                1,
                "empty",
                "either",
                "No routing plan yet".into(),
                "Generate a starting floorplan from this board now, or ask the agent in chat to propose corridors and power zones.".into(),
                "generate",
                "Generate floorplan".into(),
                "Builds an editable starting floorplan from the board's parts, net bundles, and power rails".into(),
                "Empty",
                "dim",
            )
        } else if seed {
            (
                1,
                "seed",
                "you",
                format!("Starting floorplan preview ({total} {})", routes_word(total)),
                "Not saved yet. Save this draft to review, edit, and approve routes before the agent places copper.".into(),
                "use_seed",
                "Save draft to review".into(),
                "Saves this starting floorplan as a proposed plan so you can edit, lock, and approve routes".into(),
                "Preview",
                "accent",
            )
        } else if paused && (!routing || !live) {
            (
                3,
                "paused",
                "you",
                format!("Routing paused ({done}/{total} routed)"),
                "Finished copper stays. Review or edit remaining routes below, then resume when ready.".into(),
                "resume",
                "Resume routing".into(),
                "Clears the pause so the agent can continue routing approved corridors and planes".into(),
                "Paused",
                "warn",
            )
        } else if routing {
            let hl = if !active_item.is_null() {
                let nm = st(&active_item, "name");
                let r = active_item["routed"].as_u64().unwrap_or(0);
                let t = active_item["total"].as_u64().unwrap_or(0);
                let s_i = active_item["step"].as_u64().unwrap_or(1);
                let s_n = active_item["steps"].as_u64().unwrap_or(total.max(1));
                if t > 0 {
                    format!("Routing {nm} ({r}/{t} nets · step {s_i} of {s_n})")
                } else {
                    format!("Routing {nm} (step {s_i} of {s_n})")
                }
            } else {
                format!("Routing approved plan ({done}/{total} routed)")
            };
            let det = if !live {
                "Saved routing snapshot — open the board in KiCad to monitor or stop live routing.".into()
            } else if !active_item.is_null() {
                let ly = st(&active_item, "layer");
                format!("Placing copper inside your approved corridor on {ly}. Stop routing pauses and keeps finished copper.")
            } else {
                "Placing copper only inside approved corridors and planes. Stop routing pauses and keeps finished copper.".into()
            };
            (
                3,
                "routing",
                if live { "agent" } else { "saved" },
                hl,
                det,
                if live { "stop" } else { "" },
                if live { "Stop routing".into() } else { String::new() },
                "Pauses routing and returns to planning without deleting finished copper".into(),
                "Routing",
                "accent",
            )
        } else if blocked > 0 || failed_n > 0 {
            let hl = if blocked > 0 && failed_n > 0 {
                format!("{blocked} blocked, {failed_n} failed — fix before routing")
            } else if failed_n > 0 {
                format!("{failed_n} {} failed — adjust and retry", routes_word(failed_n))
            } else {
                format!("{blocked} {} blocked by DRC or audit", routes_word(blocked))
            };
            let det = if !blocker_item.is_null() {
                let nm = st(&blocker_item, "name");
                let pt = st(&blocker_item, "problem_text");
                if !pt.is_empty() {
                    format!("{nm}: {pt}. Adjust width/layer or add a note to clear the blocker.")
                } else {
                    format!("Select {nm} to inspect the issue, adjust width or layer, then retry.")
                }
            } else {
                "Select a flagged route to inspect the problem, adjust width or layer, then retry.".into()
            };
            (
                if done > 0 || failed_n > 0 { 3 } else { 2 },
                "blocked",
                "you",
                hl,
                det,
                "inspect_blocker",
                "Inspect blocker".into(),
                "Selects the first blocked or failed route so you can fix width, layer, or notes".into(),
                "Blocked",
                "bad",
            )
        } else if awaiting > 0 {
            let hl = if edited_n > 0 && proposed_n > 0 {
                format!("{awaiting} {} to review ({edited_n} edited by you)", routes_word(awaiting))
            } else if edited_n > 0 {
                format!("{edited_n} edited {} ready to approve", routes_word(edited_n))
            } else {
                format!("{awaiting} proposed {} awaiting your approval", routes_word(awaiting))
            };
            let det = if !live {
                "Approving saves your decision; the agent starts routing once the board is open in KiCad.".into()
            } else {
                "Click any route to edit width, layer, lock, or add a note. The agent routes only what you approve.".into()
            };
            (
                2,
                "awaiting",
                "you",
                hl,
                det,
                "approve_all",
                format!("Approve all ({awaiting})"),
                format!("Approves all {awaiting} awaiting corridors and planes so the agent can route them"),
                "Awaiting review",
                "warn",
            )
        } else if status == "verified" || (total > 0 && verified == total) {
            (
                4,
                "verified",
                "done",
                format!("All {total} {} verified", routes_word(total)),
                "DRC, unrouted checks, and length/skew targets passed for every planned group.".into(),
                "",
                String::new(),
                String::new(),
                "Verified",
                "ok",
            )
        } else if status == "routed" || (total > 0 && done == total) {
            (
                4,
                "routed",
                "you",
                format!("All {total} {} placed — ready to verify", routes_word(total)),
                if live {
                    "Run Verify to check DRC, unrouted connections, and length/skew targets.".into()
                } else {
                    "Open the board in KiCad to run Verify (DRC and length/skew checks).".into()
                },
                if live { "verify" } else { "" },
                if live { "Verify plan".into() } else { String::new() },
                "Checks DRC, unrouted nets, and length/skew targets on all routed groups".into(),
                "Routed",
                "ok",
            )
        } else if approved > 0 {
            (
                3,
                "ready",
                "agent",
                format!("{approved} approved — ready for agent to route"),
                if has_asks {
                    format!("Your approval was sent to the agent. It will route only the {approved} approved items.")
                } else if !live {
                    "Open the board in KiCad, then ask the agent in chat to route your approved plan.".into()
                } else {
                    "Ask the agent in chat to route the plan. It will place copper only inside approved corridors and planes.".into()
                },
                "",
                String::new(),
                String::new(),
                "Approved",
                "accent",
            )
        } else if status == "partial" && done > 0 {
            (
                3,
                "partial",
                "you",
                format!("{done} of {total} routed ({rejected} rejected)"),
                "Re-approve rejected routes below to include them, verify completed routes, or regenerate.".into(),
                if live { "verify" } else { "" },
                if live { format!("Verify routed ({done})") } else { String::new() },
                "Checks DRC and unrouted connections on the completed routes".into(),
                "Partial",
                "warn",
            )
        } else {
            (
                2,
                "rejected",
                "you",
                format!("All {total} {} rejected", routes_word(total)),
                "Re-approve individual routes below, regenerate a fresh floorplan, or ask the agent for a new proposal.".into(),
                "redo",
                "Regenerate floorplan".into(),
                "Rebuilds unlocked routes from the board while keeping your locked items".into(),
                "Rejected",
                "bad",
            )
        };

    let actor_label = match actor {
        "you" => "Your turn",
        "agent" => if phase == "routing" { "Agent routing" } else { "Waiting on agent" },
        "saved" => "Was routing when saved",
        "done" => "Complete",
        _ => "Ready",
    };

    json!({
        "stage": stage,
        "phase": phase,
        "actor": actor,
        "actor_label": actor_label,
        "badge_label": badge_label,
        "badge_tone": badge_tone,
        "headline": headline,
        "detail": detail,
        "primary_action": primary_action,
        "primary_label": primary_label,
        "primary_hint": primary_hint,
        "mode_note": mode_note,
        "active_item": active_item,
        "blocker_item": blocker_item,
        "counts": {
            "proposed": proposed_n,
            "edited": edited_n,
            "approved": approved,
            "routed": d["routed"].as_u64().unwrap_or(0),
            "verified": verified,
            "blocked": blocked,
            "failed": failed_n,
            "rejected": rejected
        }
    })
}

/// First human-readable audit/DRC problem text on an item's derived entry, if any.
fn problem_text(d: &Value) -> String {
    d["problems"].as_array().and_then(|a| a.first()).and_then(|p| {
        p["message"].as_str().or_else(|| p["text"].as_str()).or_else(|| p["kind"].as_str())
    }).unwrap_or("").to_string()
}

/// The panel's data from a plan (with its `derived` when KiCad gave it), optionally enriched with `.kicad_pcb` geometry.
pub fn data(plan: &Value, asks: &[Value], live: bool) -> Value {
    data_with_board(plan, asks, live, None)
}

pub fn data_with_board(plan: &Value, asks: &[Value], live: bool, pcb: Option<&str>) -> Value {
    let cached = pcb.and_then(super::geom::load);
    let geom = cached.as_ref().map(|b| &b.geom);
    let named = geom.map(|g| super::geom::named_by_plan(&g.copper_layers, plan));
    let guides = cached.as_ref().map(|b| super::geom::guides_for_plan(b, plan)).unwrap_or_default();

    let groups = plan["groups"].as_array().cloned().unwrap_or_default();
    let group = |id: &str| groups.iter().find(|g| st(g, "id") == id).cloned().unwrap_or(Value::Null);
    let der = |id: &str| plan["derived"]["items"][id].clone();
    let mut layers: Vec<String> = plan["layers"].as_array().into_iter().flatten().map(|l| st(l, "layer").to_string()).collect();
    let mut rows: Vec<(String, Value)> = vec![];
    let is_seed = plan["seed"] == true;
    for c in plan["corridors"].as_array().into_iter().flatten() {
        let g = group(st(c, "group")); let d = der(st(c, "id"));
        let (r, t) = (d["routed"].as_u64().or(c["progress"]["routed"].as_u64()), d["total"].as_u64().or(c["progress"]["total"].as_u64()));
        let cid = st(c, "id");
        let ist = state(c, &d);
        let nets_arr: Vec<String> = g["nets"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        let net_preview: Vec<String> = nets_arr.iter().take(4).cloned().collect();
        let from: Vec<String> = c["from"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        let to: Vec<String> = c["to"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        let width = c["width"].as_f64().or_else(|| g["width"].as_f64());
        let imp = g["impedance"].as_str();
        let probs = d["problems"].as_array().map_or(0, Vec::len) + d["problem_count"].as_u64().unwrap_or(0) as usize;
        let why = corridor_why(&from, &to, nets_arr.len(), width, imp);
        let notes = item_notes(plan, cid);
        rows.push((st(c, "layer").to_string(), json!({"id": c["id"], "kind": "corridor", "name": g["name"].as_str().unwrap_or(st(c, "group")), "color": g["color"].as_str().unwrap_or("#8a8a8a"),
            "nets": nets_arr.len(), "net_names": net_preview, "from": from, "to": to, "why": why, "notes": notes,
            "state": ist, "state_label": state_label(ist, r, t, probs),
            "can_approve": !is_seed && matches!(ist, "proposed" | "edited" | "rejected" | "failed"),
            "can_reject": !is_seed && matches!(ist, "proposed" | "edited" | "approved"),
            "locked": c["locked"] == true, "edited": c["edited"] == true, "order": c["order"], "routed": r, "total": t,
            "width": width, "impedance": g["impedance"].clone(),
            "problems": probs, "problem_text": problem_text(&d)})));
    }
    for p in plan["planes"].as_array().into_iter().flatten() {
        let d = der(st(p, "id"));
        let pid = st(p, "id");
        let ist = state(p, &d);
        let probs = d["problems"].as_array().map_or(0, Vec::len) + d["problem_count"].as_u64().unwrap_or(0) as usize;
        let why = plane_why(p["reference"].as_str(), p["priority"].as_u64());
        let notes = item_notes(plan, pid);
        rows.push((st(p, "layer").to_string(), json!({"id": p["id"], "kind": "plane", "name": p["net"], "color": p["color"].as_str().unwrap_or("#5a7a9a"), "nets": 1,
            "why": why, "notes": notes,
            "state": ist, "state_label": state_label(ist, None, None, probs),
            "can_approve": !is_seed && matches!(ist, "proposed" | "edited" | "rejected" | "failed"),
            "can_reject": !is_seed && matches!(ist, "proposed" | "edited" | "approved"),
            "locked": p["locked"] == true, "edited": p["edited"] == true, "reference": p["reference"], "priority": p["priority"],
            "problems": probs, "problem_text": problem_text(&d)})));
    }
    for (l, _) in &rows { if !layers.contains(l) { layers.push(l.clone()) } }
    // Sort copper layers in physical stackup order (F.Cu -> In1.Cu..In30.Cu -> B.Cu -> others)
    // so sequential L1..LN numbering never duplicates L2 or misorders B.Cu.
    let layer_rank = |name: &str| -> (u8, u32) {
        if name == "F.Cu" { (0, 0) }
        else if let Some(rest) = name.strip_prefix("In").and_then(|s| s.strip_suffix(".Cu")) {
            (1, rest.parse::<u32>().unwrap_or(99))
        } else if name == "B.Cu" { (2, 0) }
        else { (3, 0) }
    };
    layers.sort_by_key(|l| layer_rank(l));
    let stack = |l: &str| plan["derived"]["stackup"][l].as_str().map(str::to_string).unwrap_or_default();
    let ls: Vec<Value> = layers.iter().enumerate().map(|(li, l)| {
        let its: Vec<&Value> = rows.iter().filter(|(x, _)| x == l).map(|(_, v)| v).collect();
        let lv = plan["layers"].as_array().into_iter().flatten().find(|x| st(x, "layer") == l).cloned().unwrap_or(json!({"status": "proposed", "role": ""}));
        let done = its.iter().filter(|v| matches!(v["state"].as_str(), Some("routed") | Some("verified"))).count();
        let approved = its.iter().filter(|v| v["state"] == "approved").count();
        let cl = named.as_ref().and_then(|g| g.iter().find(|c| c.layer == *l));
        let explicit_role = st(&lv, "role");
        let inferred_role = if !explicit_role.is_empty() {
            explicit_role
        } else if !its.is_empty() && its.iter().all(|v| v["kind"] == "plane") {
            "power"
        } else if its.iter().any(|v| v["kind"] == "corridor") {
            "signal"
        } else {
            cl.map(|c| c.role.as_str()).unwrap_or("")
        };
        let stackup_txt = stack(l);
        let subtitle = if !stackup_txt.is_empty() {
            stackup_txt.clone()
        } else {
            cl.map(|c| if c.role == inferred_role || (inferred_role == "plane" && c.role == "power") { c.subtitle.clone() } else { super::geom::subtitle_for_layer(c, inferred_role) }).unwrap_or_default()
        };
        let index = li + 1;
        let title = format!("L{} · {}", index, l);
        json!({"layer": l, "index": index, "title": title, "subtitle": subtitle, "role": if explicit_role.is_empty() { json!(inferred_role) } else { lv["role"].clone() },
            "status": lv["status"], "stackup": stackup_txt, "done": done, "approved": approved, "total": its.len(), "items": its})
    }).collect();
    let total = rows.len();
    let awaiting = rows.iter().filter(|(_, v)| matches!(v["state"].as_str(), Some("proposed") | Some("edited"))).count();
    let approved = rows.iter().filter(|(_, v)| v["state"] == "approved").count();
    let blocked = rows.iter().filter(|(_, v)| v["state"] == "blocked").count();
    let routing = rows.iter().any(|(_, v)| v["state"] == "routing");
    let done = rows.iter().filter(|(_, v)| matches!(v["state"].as_str(), Some("routed") | Some("verified"))).count();
    let routed = rows.iter().filter(|(_, v)| v["state"] == "routed").count();
    let verified = rows.iter().filter(|(_, v)| v["state"] == "verified").count();
    let failed = rows.iter().filter(|(_, v)| v["state"] == "failed").count();
    let rejected = rows.iter().filter(|(_, v)| matches!(v["state"].as_str(), Some("rejected") | Some("failed"))).count();
    let status = if total == 0 { "empty" }
        else if blocked > 0 || failed > 0 { "blocked" }
        else if routing { "routing" }
        else if awaiting > 0 { "awaiting" }
        else if verified == total { "verified" }
        else if done == total { "routed" }
        else if approved > 0 { "ready" }
        else if done > 0 { "partial" }
        else { "rejected" };
    let stackup_summary = plan["derived"]["stackup_summary"].as_str().map(str::to_string).unwrap_or_else(|| {
        ls.iter().filter_map(|l| {
            let txt = l["stackup"].as_str().filter(|s| !s.is_empty()).or_else(|| l["subtitle"].as_str()).unwrap_or("");
            (!txt.is_empty()).then(|| format!("{}: {txt}", l["layer"].as_str().unwrap_or("")))
        }).collect::<Vec<_>>().join(" · ")
    });
    let impedances = plan["derived"]["impedances"].clone();
    let draw = draw_enriched(plan, &rows, &guides);
    let board = geom
        .map(|g| super::geom::board_json(g, plan, 180))
        .unwrap_or_else(|| json!({"bbox": super::geom::fallback_bbox(plan), "outline": [], "parts": []}));
    let copper_layers: Value = if let Some(g) = &named.as_ref().filter(|g| g.len() >= ls.len() && ls.iter().all(|l| g.iter().any(|c| c.layer == l["layer"].as_str().unwrap_or("")))) {
        json!(g)
    } else {
        json!(ls.iter().map(|l| json!({"layer": l["layer"], "index": l["index"], "role": l["role"], "title": l["title"], "subtitle": l["subtitle"]})).collect::<Vec<_>>())
    };
    let rev = plan["revision"].as_u64().map_or(Value::Null, |n| json!(n));
    // component groups (place.rs), as they are drawn: under the parts, by state
    let boxes: std::collections::HashMap<String, [f64; 4]> = geom.map(|g| g.parts.iter().map(|p| (p.r.clone(), p.b)).collect()).unwrap_or_default();
    let list = plan["placements"].as_array().cloned().unwrap_or_default();
    let stray = if boxes.is_empty() { vec![] } else { super::place::check(&list, &boxes) };
    let placements: Vec<Value> = list.iter().map(|p| {
        let out: Vec<&Value> = stray.iter().filter(|s| s["group"] == p["id"]).map(|s| &s["part"]).collect();
        json!({"id": p["id"], "name": p["name"], "color": p["color"].as_str().unwrap_or("#7aa2f7"), "parts": p["parts"], "bounds": p["bounds"], "locked": p["locked"] == true,
            "edited": p["edited"] == true, "state": super::place::state(p), "note": p["note"].as_str().unwrap_or(""), "outside": out})
    }).collect();
    let groups_awaiting = placements.iter().filter(|p| matches!(p["state"].as_str(), Some("proposed" | "edited"))).count();
    let mut out = json!({"placements": placements, "groups_awaiting": groups_awaiting, "seed": plan["seed"] == true, "draw": draw, "board": board, "copper_layers": copper_layers, "notes": plan["notes"], "constraints": plan["constraints"],
        "badge": {"n": awaiting + blocked, "tone": if blocked > 0 { "bad" } else if awaiting > 0 { "warn" } else { "" }}, "revision": rev, "live": live,
        "total": total, "awaiting": awaiting, "approved": approved, "blocked": blocked, "routing": routing, "done": done, "routed": routed, "verified": verified, "rejected": rejected,
        "status": status, "stackup_summary": stackup_summary, "impedances": impedances, "asks": asks, "layers": ls, "empty": rows.is_empty()});
    out["guide"] = build_guide(&out);
    out
}

/// What the viewers draw over the board (bands and regions, the floorplanner's look per state): corridors as bands along their
/// path at their width, plane regions as their outline; millimetres, board coordinates. At most `MAX_POINTS` points in all (the info's bound).
pub const MAX_POINTS: usize = 3000;
pub fn draw(plan: &Value, rows: &[(String, Value)]) -> Value {
    draw_enriched(plan, rows, &std::collections::HashMap::new())
}

fn take_pts(left: &mut usize, pts: &Value) -> Option<Value> {
    let n = pts.as_array().map_or(0, Vec::len);
    if n == 0 || n > *left { return None }
    *left -= n;
    Some(pts.clone())
}

fn draw_enriched(plan: &Value, rows: &[(String, Value)], guides: &std::collections::HashMap<String, Vec<[f64; 4]>>) -> Value {
    let row = |id: &str| rows.iter().find(|(_, v)| v["id"] == id).map(|(_, v)| v);
    let state = |id: &str| row(id).map(|v| v["state"].clone()).unwrap_or(json!("proposed"));
    let colour = |id: &str| row(id).map(|v| v["color"].clone()).unwrap_or(json!("#8a8a8a"));
    let nets = |id: &str| row(id).map(|v| v["nets"].clone()).unwrap_or(json!(0));
    let mut left = MAX_POINTS;
    let bands: Vec<Value> = plan["corridors"].as_array().into_iter().flatten().filter_map(|c| {
        let id = st(c, "id");
        let r = row(id);
        let g = guides.get(id).cloned().unwrap_or_default();
        let path = take_pts(&mut left, &c["path"])?;
        let vias = c["vias"].as_array().map(|a| {
            let take_n = a.len().min(64).min(left);
            left -= take_n;
            Value::Array(a.iter().take(take_n).cloned().collect())
        }).unwrap_or_else(|| c["vias"].clone());
        let names: Vec<Value> = plan["groups"].as_array().into_iter().flatten().find(|x| st(x, "id") == st(c, "group")).and_then(|x| x["nets"].as_array()).map(|a| a.iter().take(16).cloned().collect()).unwrap_or_default();
        Some(json!({"id": id, "layer": c["layer"], "net_names": names, "width": c["width"].as_f64().unwrap_or(1.0), "path": path, "state": state(id), "color": colour(id), "nets": nets(id), "vias": vias,
            "name": r.map(|v| v["name"].clone()).unwrap_or(json!(id)), "group": c["group"], "locked": c["locked"] == true, "edited": c["edited"] == true, "order": c["order"],
            "from": c["from"], "to": c["to"], "impedance": r.map(|v| v["impedance"].clone()).unwrap_or(Value::Null), "guides": g,
            "problem_text": r.map(|v| v["problem_text"].clone()).unwrap_or(json!(""))}))
    }).collect();
    let regions: Vec<Value> = plan["planes"].as_array().into_iter().flatten().filter_map(|p| {
        let id = st(p, "id");
        let r = row(id);
        let rings = match super::norm_outline(&p["outline"]) {
            Ok(Value::Array(rs)) => rs,
            _ => return None,
        };
        let outer = take_pts(&mut left, rings.first()?)?;
        let mut holes = Vec::new();
        for h in rings.iter().skip(1) {
            if let Some(kept) = take_pts(&mut left, h) {
                holes.push(kept);
            } else {
                break;
            }
        }
        let area = |r: &Value| -> f64 { let a = r.as_array().cloned().unwrap_or_default(); (0..a.len()).map(|i| { let (p, q) = (&a[i], &a[(i + 1) % a.len()]); p[0].as_f64().unwrap_or(0.0) * q[1].as_f64().unwrap_or(0.0) - q[0].as_f64().unwrap_or(0.0) * p[1].as_f64().unwrap_or(0.0) }).sum::<f64>().abs() * 0.5 };
        let mm2 = (area(&outer) - holes.iter().map(&area).sum::<f64>()).max(0.0).round();
        Some(json!({"id": id, "layer": p["layer"], "net": p["net"], "rail": p["net"], "area_mm2": mm2, "outline": outer, "holes": holes, "state": state(id), "color": colour(id),
            "locked": p["locked"] == true, "edited": p["edited"] == true, "reference": p["reference"], "priority": p["priority"],
            "problem_text": r.map(|v| v["problem_text"].clone()).unwrap_or(json!(""))}))
    }).collect();
    json!({"bands": bands, "regions": regions})
}

/// Keep the published `mgmt.plan.<digest>` payload safely within the 64 KiB `hub.set_info` limit.
pub fn fit_info_budget(d: &mut Value) {
    const BUDGET: usize = 58 * 1024;
    if d.to_string().len() <= BUDGET { return }
    d["board_trimmed"] = json!(true);

    if let Some(bands) = d["draw"]["bands"].as_array_mut() {
        for b in bands.iter_mut() {
            if let Some(gs) = b["guides"].as_array_mut() {
                if gs.len() > 6 { gs.truncate(6); }
            }
        }
    }
    if d.to_string().len() <= BUDGET { return }

    if let Some(bands) = d["draw"]["bands"].as_array_mut() {
        for b in bands.iter_mut() { b["guides"] = json!([]); }
    }
    if d.to_string().len() <= BUDGET { return }

    for cap in [80usize, 40, 0] {
        if let Some(parts) = d["board"]["parts"].as_array_mut() {
            if parts.len() > cap { parts.truncate(cap); }
        }
        if d.to_string().len() <= BUDGET { return }
    }

    if let Some(ps) = d["placements"].as_array_mut() {
        for p in ps.iter_mut() { if let Some(a) = p["parts"].as_array_mut() { a.truncate(12) } p["outside"] = json!([]); }
    }
    if d.to_string().len() <= BUDGET { return }
    if let Some(regions) = d["draw"]["regions"].as_array_mut() {
        for r in regions.iter_mut() { r["holes"] = json!([]); }
    }
    if let Some(bands) = d["draw"]["bands"].as_array_mut() {
        for b in bands.iter_mut() { b["vias"] = json!([]); }
    }
    if let Some(board) = d.get_mut("board").and_then(Value::as_object_mut) {
        board.insert("outline".into(), json!([]));
    }
    if d.to_string().len() <= BUDGET { return }

    if let Some(draw) = d.get_mut("draw").and_then(Value::as_object_mut) {
        draw.insert("bands".into(), json!([]));
        draw.insert("regions".into(), json!([]));
    }
    if d.to_string().len() <= BUDGET { return }

    if let Some(obj) = d.as_object_mut() {
        obj.insert("placements".into(), json!([]));
        obj.insert("notes".into(), json!([]));
        obj.insert("constraints".into(), json!([]));
        obj.insert("impedances".into(), json!([]));
        obj.insert("stackup_summary".into(), json!(""));
    }
    if d.to_string().len() <= BUDGET { return }

    if let Some(layers) = d["layers"].as_array_mut() {
        for l in layers.iter_mut() {
            if let Some(items) = l["items"].as_array_mut() {
                for it in items.iter_mut() {
                    if let Some(obj) = it.as_object_mut() {
                        obj.insert("problem_text".into(), json!(""));
                    }
                }
            }
        }
    }
    while d.to_string().len() > BUDGET {
        let Some(layers) = d["layers"].as_array_mut() else { break };
        let mut shrunk = false;
        for l in layers.iter_mut().rev() {
            if let Some(items) = l["items"].as_array_mut() {
                if !items.is_empty() {
                    let keep = items.len() / 2;
                    items.truncate(keep);
                    shrunk = true;
                    break;
                }
            }
        }
        if !shrunk {
            layers.clear();
            break;
        }
    }
    if d.to_string().len() > BUDGET {
        if let Some(obj) = d.as_object_mut() {
            for k in ["copper_layers", "elsewhere", "asks"] {
                if obj.contains_key(k) {
                    obj.insert(k.into(), json!([]));
                }
                if serde_json::Value::Object(obj.clone()).to_string().len() <= BUDGET {
                    return;
                }
            }
            if obj.contains_key("keys_note") {
                obj.insert("keys_note".into(), json!(""));
            }
        }
    }
    if d.to_string().len() > BUDGET {
        let badge_n = d["badge"]["n"].as_u64().unwrap_or(0);
        let badge_tone = d["badge"]["tone"].as_str().filter(|s| s.len() <= 16).unwrap_or("");
        let rev = d["revision"].as_u64().map_or(Value::Null, |n| json!(n));
        let live = d["live"] == true;
        let empty = d["empty"] == true;
        let on = d["on"] == true;
        let status = d["status"].as_str().filter(|s| s.len() <= 32).unwrap_or("empty");
        let guide = build_guide(d);
        *d = json!({
            "badge": {"n": badge_n, "tone": badge_tone},
            "on": on,
            "empty": empty,
            "live": live,
            "revision": rev,
            "status": status,
            "guide": guide,
            "board_trimmed": true,
            "board": {"bbox": [0, 0, 100, 70], "outline": [], "parts": []},
            "draw": {"bands": [], "regions": []},
            "layers": []
        });
    }
}

/// The board of a project's .kicad_pro.
pub fn pcb_of(pro: &str) -> String { crate::files::kicad::project::read(&Path::new(pro).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()).pcb }
/// The plan as it is now: the open KiCad's (live, with derived data) when the board is open there, else the saved `<board>.kicad_plan`
/// (no background KiCad is started for it). Null without either.
pub async fn plan_now(hub: &Arc<Hub>, pcb: &str) -> (Value, bool) {
    let pro = crate::files::kicad::project::read(&Path::new(pcb).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()).pro;
    if crate::files::kicad::embed::gui_route(&pro).is_some() { if let Ok(p) = super::read_plan(hub, None, pcb, true).await { return (p, true) } }
    let f = Path::new(pcb).with_extension("kicad_plan");
    (tokio::task::spawn_blocking(move || {
        if std::fs::symlink_metadata(&f).is_ok_and(|md| md.file_type().is_symlink()) {
            return None;
        }
        std::fs::read_to_string(f).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
    }).await.ok().flatten().unwrap_or(Value::Null), false)
}
/// The plan as the panel shows it, with its component groups: the plan as it is now; for a board with no plan items yet, the starting
/// floorplan made from the board (`seed: true`, nothing of it saved). Answers (plan, live, seed).
pub async fn plan_shown(hub: &Arc<Hub>, pcb: &str) -> (Value, bool, bool) {
    let (mut plan, live) = plan_now(hub, pcb).await;
    let mut seeded = false;
    if super::items(&plan).is_empty() {
        let p = pcb.to_string();
        if let Some(s) = tokio::task::spawn_blocking(move || super::seed_now(&p)).await.ok().flatten().filter(|s| !super::auto::is_empty(s)) {
            // the person's notes and constraints stay
            let (notes, cons) = (plan["notes"].clone(), plan["constraints"].clone());
            plan = s; seeded = true;
            if notes.is_array() { plan["notes"] = notes } if cons.is_array() { plan["constraints"] = cons }
        }
    }
    if !plan.is_null() { plan["placements"] = json!(super::placements_now(pcb).await); plan["seed"] = json!(seeded); }
    (plan, live, seeded)
}
/// Overlay host-tracked in-flight `plan_route` activity onto a live, unpaused panel so clients
/// immediately show `Routing` + `Stop routing` while KiCad's synchronous `RoutePlan` executes.
pub fn apply_in_flight(d: &mut Value, pcb: &str) {
    if d["live"] != true || d["paused"] == true { return }
    let Some(ids) = super::in_flight_ids(pcb) else { return };
    d["routing"] = json!(true);
    let mut marked = false;
    if let Some(layers) = d.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in layers.iter_mut() {
            if let Some(items) = layer.get_mut("items").and_then(Value::as_array_mut) {
                for it in items.iter_mut() {
                    if it["state"].as_str() == Some("routing") { marked = true; continue }
                    if it["state"].as_str() != Some("approved") { continue }
                    let id = it["id"].as_str().unwrap_or("");
                    let matches = ids.is_empty() || ids.iter().any(|x| x == id);
                    if matches && !marked {
                        it["state"] = json!("routing");
                        it["state_label"] = json!("Routing");
                        marked = true;
                    }
                }
            }
        }
    }
}

/// Publish the panel for a project (its .kicad_pro): the open KiCad's plan, else the saved one.
pub async fn publish(hub: &Arc<Hub>, pro: &str) {
    let pcb = pcb_of(pro); if pcb.is_empty() { return }
    let (plan, live, _) = plan_shown(hub, &pcb).await;
    let mut d = if plan.is_null() { json!({"badge": {"n": 0, "tone": ""}, "empty": true, "live": live, "layers": []}) } else { data_with_board(&plan, &super::events::open_asks(&pcb), live, Some(&pcb)) };
    // the person's switch, pause state, and plans an agent asked about on the project's other boards
    d["on"] = json!(super::is_on(hub.setting(super::SETTING).await.as_deref().unwrap_or("")));
    d["paused"] = json!(super::is_paused(&pcb));
    apply_in_flight(&mut d, &pcb);
    d["guide"] = build_guide(&d);
    let top = project_top(pro);
    d["elsewhere"] = json!(elsewhere(&super::events::asking_boards(), &pcb, &top));
    if d["empty"] == true && !d["elsewhere"].as_array().map_or(true, Vec::is_empty) { d["badge"] = json!({"n": d["elsewhere"].as_array().map_or(0, Vec::len), "tone": "warn"}) }
    // a KiCad whose own keys in plan view are not the plan's: the panel says to approve here
    if let Some(n) = crate::files::kicad::embed::gui_route(pro).and_then(|r| super::keys_note(&r.caps)) { d["keys_note"] = json!(n); }
    fit_info_budget(&mut d);
    mgmt::publish(hub, "plan", pro, d).await;
}

/// The project a .kicad_pro belongs to: the nearest folder above it holding `.git` or `.backplane.json` (a worktree path as its main checkout's).
pub fn project_top(pro: &str) -> String {
    let main = crate::files::kicad::canonical::main_of(pro);
    Path::new(&main).ancestors().skip(1).find(|d| d.join(".git").exists() || d.join(".backplane.json").exists())
        .map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
}
/// Of the boards with an agent's open request for approval, the others under the same folder as this one: [{pcb, name}].
pub fn elsewhere(asking: &[String], pcb: &str, top: &str) -> Vec<Value> {
    let top = top.trim_end_matches('/');
    asking.iter().filter(|b| b.as_str() != pcb && !top.is_empty() && b.starts_with(&format!("{top}/")))
        .map(|b| json!({"pcb": b, "rel": &b[top.len() + 1..], "name": Path::new(b).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default()})).collect()
}
/// `plan.focus {pro, id}`: the item's nets (a corridor's group, a plane's net) and the parts it runs between, selected and zoomed in KiCad.
pub async fn focus(hub: &Arc<Hub>, pro: &str, id: &str) -> Result<Value, String> {
    let pcb = pcb_of(pro);
    let plan = super::read_plan(hub, None, &pcb, false).await?;
    let (mut nets, mut refs, mut layer): (Vec<Value>, Vec<Value>, String) = (vec![], vec![], String::new());
    if let Some(c) = plan["corridors"].as_array().into_iter().flatten().find(|c| st(c, "id") == id) {
        if let Some(g) = plan["groups"].as_array().into_iter().flatten().find(|g| st(g, "id") == st(c, "group")) { nets = g["nets"].as_array().cloned().unwrap_or_default() }
        for k in ["from", "to"] { refs.extend(c[k].as_array().cloned().unwrap_or_default()) }
        layer = st(c, "layer").to_string();
    } else if let Some(p) = plan["planes"].as_array().into_iter().flatten().find(|p| st(p, "id") == id) { nets.push(p["net"].clone()); layer = st(p, "layer").to_string() }
    else { return Err(format!("no item {id} in the plan")) }
    // selecting the board's copper ends KiCad's plan tool, which (bp.13 batch 5 on) leaves plan view: a person who pressed the row in
    // plan view is put back in it (bp.13 batch 11 `plan-view-api` serves the toggle there), the zoom kept
    let in_view = |m: &Value| m["in_plan_view"] == true;
    let was = super::call(hub, None, &pcb, "GetPlan", json!({"board": crate::fab::setup::spec(&pcb), "derived": false})).await.map_or(false, |m| in_view(&m));
    // a KiCad with `plan-select` (bp.13 batch 12): in plan view the row selects the plan item itself, as a click would (W/A/R act on it),
    // its layer active, zoomed, plan view kept. Without it: the copper selected and, from plan view, the re-entry below.
    if let (true, Some(route)) = (was, crate::files::kicad::embed::gui_route(pro).filter(|r| r.caps.iter().any(|c| c == PLAN_SELECT))) {
        let o = crate::files::kicad::embed::gui_call(&route, &format!("{}SelectPlanItems", super::NS), json!({"board": crate::fab::setup::spec(&pcb), "ids": [id], "zoom": true})).await;
        if o["ok"] == true {
            let m = &o["message"];
            let active = m["active_layer"].as_str().unwrap_or(&layer).to_string();
            return Ok(json!({"kicad": true, "via": "SelectPlanItems", "plan_view": if m["in_plan_view"] == true { "kept" } else { "left" }, "layer": active, "layer_active": true,
                "selected": m["selected"].clone(), "missing": if m["missing"].is_null() { json!([]) } else { m["missing"].clone() }}))
        }
        if o["status"] == "AS_BAD_REQUEST" { return Err(format!("KiCad has no plan item {id}")) }
    }
    let mut v = crate::files::kicad::xprobe::select(hub, &json!({"project": pro, "references": refs, "nets": nets, "pins": [], "show": "PCB", "zoom": true})).await?;
    if was {
        let now = super::call(hub, None, &pcb, "GetPlan", json!({"board": crate::fab::setup::spec(&pcb), "derived": false})).await.map_or(true, |m| in_view(&m));
        if !now { if let Some(route) = crate::files::kicad::embed::gui_route(pro) {
            let o = crate::files::kicad::embed::gui_call(&route, "kiapi.common.commands.RunAction", json!({"action": "pcbnew.Plan.togglePlanView"})).await;
            v["plan_view"] = json!(if o["ok"] == true { "kept" } else { "left" });
        } } else { v["plan_view"] = json!("kept") }
    }
    // the item's layer made active, so in plan view the person sees (and can click) the item itself; a KiCad that refuses it (plan view
    // busy to the API before bp.13 batch 11) keeps its layer, and the answer says so
    if let (false, Some(route)) = (layer.is_empty(), crate::files::kicad::embed::gui_route(pro)) {
        let o = crate::files::kicad::embed::gui_call(&route, "kiapi.board.commands.SetActiveLayer", json!({"board": crate::fab::setup::spec(&pcb), "layer": board_layer(&layer)})).await;
        v["layer"] = json!(layer); v["layer_active"] = json!(o["ok"].as_bool().unwrap_or(false));
        if o["ok"] != true { v["layer_note"] = json!(format!("KiCad kept its layer: {}", o["error"].as_str().or(o["status"].as_str()).unwrap_or("no answer"))) }
    }
    Ok(v)
}
/// The runtime capability for selecting plan items by id (kiapi.backplane.plan.SelectPlanItems {board, ids, zoom} -> {selected, missing,
/// active_layer, in_plan_view}; bp.13 batch 12, else bp.13.1).
pub const PLAN_SELECT: &str = "plan-select";
/// KiCad's API name of a board layer ("B.Cu" -> "BL_B_Cu", "In1.Cu" -> "BL_In1_Cu").
pub fn board_layer(name: &str) -> String { format!("BL_{}", name.replace('.', "_")) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn plan_panel_focus_names_kicads_layer() { assert_eq!(board_layer("B.Cu"), "BL_B_Cu"); assert_eq!(board_layer("In1.Cu"), "BL_In1_Cu"); assert_eq!(board_layer("F.Cu"), "BL_F_Cu") }
    #[test] fn plan_panel_states_layers_and_what_awaits_the_person() {
        let plan = json!({"revision": 4, "layers": [{"layer": "In1.Cu", "role": "signal", "status": "proposed"}, {"layer": "In2.Cu", "role": "power", "status": "approved"}],
            "groups": [{"id": "g1", "name": "DDR DQ0-7", "color": "#e8a33d", "nets": ["A", "B", "C"]}],
            "corridors": [{"id": "c1", "group": "g1", "layer": "In1.Cu", "status": "proposed"}, {"id": "c2", "group": "g1", "layer": "In1.Cu", "status": "proposed", "edited": true},
                {"id": "c3", "group": "g1", "layer": "In1.Cu", "status": "routing", "progress": {"routed": 9, "total": 14}}, {"id": "c4", "group": "g1", "layer": "In1.Cu", "status": "approved"}],
            "planes": [{"id": "p1", "net": "GND", "layer": "In2.Cu", "status": "approved", "reference": "In1.Cu"}],
            "derived": {"items": {"c4": {"problems": [{"kind": "crossing"}]}}, "stackup": {"In1.Cu": "Stripline between GND2 and GND3"}}});
        let d = data(&plan, &[], true);
        let l1 = &d["layers"][0]; assert_eq!((l1["layer"].clone(), l1["stackup"].clone()), (json!("In1.Cu"), json!("Stripline between GND2 and GND3")));
        assert_eq!(l1["items"].as_array().unwrap().iter().map(|i| i["state"].as_str().unwrap()).collect::<Vec<_>>(), ["proposed", "edited", "routing", "blocked"]);
        assert_eq!((l1["items"][2]["routed"].clone(), l1["items"][2]["total"].clone(), l1["items"][0]["nets"].clone(), l1["items"][0]["name"].clone()), (json!(9), json!(14), json!(3), json!("DDR DQ0-7")));
        assert_eq!(d["layers"][1]["items"][0]["reference"], "In1.Cu");
        assert_eq!((d["awaiting"].clone(), d["blocked"].clone(), d["routing"].clone()), (json!(2), json!(1), json!(true)));
        assert_eq!(d["badge"], json!({"n": 3, "tone": "bad"}));
        assert_eq!(data(&json!({}), &[], false)["empty"], true);
        let mut p2 = plan.clone(); p2["corridors"][0]["path"] = json!([[10.0, 20.0], [30.0, 20.0]]); p2["corridors"][0]["width"] = json!(2.4); p2["planes"][0]["outline"] = json!([[[0, 0], [5, 0], [5, 5]]]);
        let dr = data(&p2, &[], true)["draw"].clone();
        assert_eq!((dr["bands"].as_array().unwrap().len(), dr["bands"][0]["width"].clone(), dr["bands"][0]["state"].clone(), dr["bands"][0]["color"].clone()), (1, json!(2.4), json!("proposed"), json!("#e8a33d")), "corridors without a path are not drawn");
        assert_eq!(dr["regions"][0]["outline"].as_array().unwrap().len(), 3);
    }
    #[test] fn plan_panel_names_a_plan_waiting_on_another_board_of_the_project() {
        let asking = vec!["/p/Nodes/A_new/A_new.kicad_pcb".to_string(), "/p/Nodes/A/A.kicad_pcb".to_string(), "/q/B/B.kicad_pcb".to_string()];
        let e = elsewhere(&asking, "/p/Nodes/A/A.kicad_pcb", "/p");
        assert_eq!(e, vec![json!({"pcb": "/p/Nodes/A_new/A_new.kicad_pcb", "rel": "Nodes/A_new/A_new.kicad_pcb", "name": "A_new"})], "this board and other projects' boards are left out");
        assert!(elsewhere(&asking, "/p/x.kicad_pcb", "").is_empty());
    }
    #[test] fn plan_panel_counts_summary_impedances_and_item_details() {
        let plan = json!({
            "revision": 7,
            "layers": [{"layer": "F.Cu", "role": "signal", "status": "approved"}],
            "groups": [{"id": "usb", "name": "USB_DP/DM", "color": "#4f8df5", "nets": ["USB_P", "USB_N"], "width": 0.25, "impedance": "90 ohm diff"}],
            "corridors": [
                {"id": "c1", "group": "usb", "layer": "F.Cu", "status": "verified", "progress": {"routed": 2, "total": 2}},
                {"id": "c2", "group": "usb", "layer": "F.Cu", "status": "approved"}
            ],
            "planes": [{"id": "p1", "net": "GND", "layer": "F.Cu", "status": "routed"}],
            "derived": {
                "stackup": {"F.Cu": "Microstrip over GND"},
                "impedances": ["90 ohm diff USB", "50 ohm SE"],
                "items": {"c2": {"problems": [{"message": "Clearance violation near U3"}]}}
            }
        });
        let d = data(&plan, &[], true);
        assert_eq!((d["total"].as_u64(), d["done"].as_u64(), d["verified"].as_u64(), d["routed"].as_u64(), d["blocked"].as_u64()), (Some(3), Some(2), Some(1), Some(1), Some(1)));
        assert_eq!(d["status"], "blocked");
        assert_eq!(d["stackup_summary"], "F.Cu: Microstrip over GND");
        assert_eq!(d["impedances"], json!(["90 ohm diff USB", "50 ohm SE"]));
        let c1 = &d["layers"][0]["items"][0];
        assert_eq!((c1["width"].as_f64(), c1["impedance"].as_str()), (Some(0.25), Some("90 ohm diff")));
        assert_eq!(d["layers"][0]["items"][1]["problem_text"], "Clearance violation near U3");
        assert!(crate::api::RpcHandler::methods(&crate::plan::Rpc).contains(&"plan.verify"));

        let rejected_only = json!({"corridors": [{"id": "c1", "group": "usb", "layer": "F.Cu", "status": "rejected"}]});
        assert_eq!(data(&rejected_only, &[], false)["status"], "rejected");
        let failed_item = json!({"corridors": [{"id": "c1", "group": "usb", "layer": "F.Cu", "status": "failed"}]});
        assert_eq!(data(&failed_item, &[], false)["status"], "blocked");
        let partial_plan = json!({"corridors": [
            {"id": "c1", "group": "usb", "layer": "F.Cu", "status": "routed"},
            {"id": "c2", "group": "usb", "layer": "F.Cu", "status": "rejected"}
        ]});
        assert_eq!(data(&partial_plan, &[], false)["status"], "partial");
    }
    #[test] fn plan_panel_enriches_board_geometry_and_respects_info_budget() {
        let pcb = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/files/fixtures/plot/ecc83-pp.kicad_pcb");
        let plan = json!({
            "revision": 2,
            "layers": [{"layer": "F.Cu", "role": "signal", "status": "proposed"}],
            "groups": [{"id": "g1", "name": "SignalA", "color": "#14b8a6", "nets": ["Net-(U1A-K)", "GND"]}],
            "corridors": [{"id": "c1", "group": "g1", "layer": "F.Cu", "path": [[120.0, 100.0], [150.0, 100.0]], "width": 2.0, "from": ["U1"], "to": ["P2"], "status": "proposed"}]
        });
        let d = data_with_board(&plan, &[], false, Some(pcb.to_str().unwrap()));
        assert!(!d["board"]["outline"].as_array().unwrap().is_empty());
        assert!(!d["board"]["parts"].as_array().unwrap().is_empty());
        assert_eq!(d["layers"][0]["title"], "L1 · F.Cu");
        assert!(d["layers"][0]["subtitle"].as_str().unwrap().contains("1510 µm"));
        assert_eq!(d["draw"]["bands"][0]["name"], "SignalA");

        // Ensure oversized payload (>58 KiB) is shrunk safely under 64 KiB
        let huge_parts: Vec<Value> = (0..1200).map(|i| json!({"r": format!("R{i}"), "s": "F", "b": [1.0, 2.0, 3.0, 4.0], "o": false})).collect();
        let huge_guides: Vec<Value> = (0..1500).map(|i| json!([i as f64, 1.0, (i + 1) as f64, 2.0])).collect();
        let mut big = json!({
            "board": {"bbox": [0, 0, 100, 100], "outline": [], "parts": huge_parts},
            "draw": {"bands": [{"id": "c1", "guides": huge_guides, "path": vec![json!([0, 0]); 200]}], "regions": []}
        });
        assert!(big.to_string().len() > 58 * 1024);
        fit_info_budget(&mut big);
        assert!(big.to_string().len() <= 58 * 1024);
        assert_eq!(big["board_trimmed"], true);

        // Verify holes count against MAX_POINTS and massive notes/holes/items are trimmed <= 58 KiB
        let hole_pts: Vec<Value> = (0..(MAX_POINTS - 5)).map(|i| json!([i as f64, 1.0])).collect();
        let mut huge_plan = json!({
            "layers": [{"layer": "In1.Cu", "role": "power", "status": "proposed"}],
            "planes": [{"id": "p1", "net": "GND", "layer": "In1.Cu", "outline": [[[0, 0], [10, 0], [10, 10], [0, 10]], hole_pts.clone(), hole_pts], "status": "proposed"}]
        });
        let dr_holes = data(&huge_plan, &[], false);
        assert_eq!(dr_holes["draw"]["regions"][0]["holes"].as_array().unwrap().len(), 1, "second huge hole exceeds MAX_POINTS and is dropped");
        huge_plan["notes"] = json!((0..400).map(|i| json!({"id": format!("n{i}"), "text": "a".repeat(250)})).collect::<Vec<_>>());
        huge_plan["corridors"] = json!((0..250).map(|i| json!({"id": format!("c{i}"), "group": "g1", "layer": "F.Cu", "path": [[1, 1], [2, 2]], "status": "proposed"})).collect::<Vec<_>>());
        let mut huge_d = data(&huge_plan, &[], false);
        huge_d["copper_layers"] = json!((0..500).map(|i| json!({"layer": format!("In{i}.Cu"), "subtitle": "x".repeat(80)})).collect::<Vec<_>>());
        huge_d["asks"] = json!((0..200).map(|i| json!({"id": format!("a{i}"), "note": "y".repeat(120)})).collect::<Vec<_>>());
        huge_d["elsewhere"] = json!((0..200).map(|i| json!({"name": format!("b{i}"), "rel": "z".repeat(120)})).collect::<Vec<_>>());
        assert!(huge_d.to_string().len() > 58 * 1024);
        fit_info_budget(&mut huge_d);
        assert!(huge_d.to_string().len() <= 58 * 1024);
        assert_eq!(huge_d["board_trimmed"], true);

        let mut crazy_rev = json!({"revision": "x".repeat(100_000), "badge": {"n": 1, "tone": "warn"}, "layers": []});
        fit_info_budget(&mut crazy_rev);
        assert!(crazy_rev.to_string().len() <= 58 * 1024);
        assert_eq!(crazy_rev["board_trimmed"], true);
        assert!(crazy_rev["guide"]["phase"].is_string(), "guide survives tightest budget trim");
    }

    #[test] fn plan_panel_guide_covers_all_workflow_phases_and_item_rationale() {
        // Off + empty
        let mut off = json!({"empty": true, "on": false, "live": false, "layers": []});
        off["guide"] = build_guide(&off);
        assert_eq!((off["guide"]["stage"].as_u64(), off["guide"]["phase"].as_str(), off["guide"]["primary_action"].as_str()), (Some(0), Some("off"), Some("enable")));

        // On + empty
        let mut empty_on = json!({"empty": true, "on": true, "live": true, "layers": []});
        empty_on["guide"] = build_guide(&empty_on);
        assert_eq!((empty_on["guide"]["stage"].as_u64(), empty_on["guide"]["phase"].as_str(), empty_on["guide"]["primary_action"].as_str()), (Some(1), Some("empty"), Some("generate")));

        // Seed preview
        let seed_plan = json!({"seed": true, "layers": [{"layer": "F.Cu", "role": "signal", "status": "proposed"}],
            "groups": [{"id": "g1", "name": "USB_D", "nets": ["USB_DP", "USB_DM"], "width": 0.25, "impedance": "90 ohm diff"}],
            "corridors": [{"id": "c1", "group": "g1", "layer": "F.Cu", "from": ["U1"], "to": ["J2"], "status": "proposed"}]});
        let mut d_seed = data(&seed_plan, &[], true);
        d_seed["on"] = json!(true);
        d_seed["guide"] = build_guide(&d_seed);
        assert_eq!((d_seed["guide"]["stage"].as_u64(), d_seed["guide"]["phase"].as_str(), d_seed["guide"]["primary_action"].as_str()), (Some(1), Some("seed"), Some("use_seed")));
        let item0 = &d_seed["layers"][0]["items"][0];
        assert_eq!(item0["state_label"], "Proposed");
        assert_eq!(item0["why"], "U1 → J2 · 2 nets · 0.25mm · 90 ohm diff");
        assert_eq!(item0["can_approve"], false, "unsaved seed items cannot be approved directly");
        assert_eq!(item0["can_reject"], false, "unsaved seed items cannot be rejected directly");

        // Awaiting with edited + note + offline !live copy consistency
        let awaiting_plan = json!({"layers": [{"layer": "F.Cu", "role": "signal", "status": "proposed"}],
            "groups": [{"id": "g1", "name": "SPI", "nets": ["SCK", "MOSI", "MISO"]}],
            "corridors": [
                {"id": "c1", "group": "g1", "layer": "F.Cu", "status": "proposed", "edited": true},
                {"id": "c2", "group": "g1", "layer": "F.Cu", "status": "proposed"}
            ],
            "notes": [{"id": "n1", "target": "c1", "text": "Keep away from crystal"}]});
        let mut d_wait = data(&awaiting_plan, &[], false);
        d_wait["on"] = json!(true);
        d_wait["guide"] = build_guide(&d_wait);
        assert_eq!((d_wait["guide"]["stage"].as_u64(), d_wait["guide"]["phase"].as_str(), d_wait["guide"]["primary_action"].as_str()), (Some(2), Some("awaiting"), Some("approve_all")));
        assert!(d_wait["guide"]["detail"].as_str().unwrap().contains("Approving saves your decision"));
        assert!(d_wait["guide"]["headline"].as_str().unwrap().contains("1 edited by you"));
        assert_eq!(d_wait["layers"][0]["items"][0]["can_approve"], true);
        assert_eq!(d_wait["layers"][0]["items"][0]["notes"], json!(["Keep away from crystal"]));

        // Ready (approved, waiting for agent to route)
        let ready_plan = json!({"layers": [{"layer": "F.Cu", "role": "signal", "status": "approved"}],
            "groups": [{"id": "g1", "name": "SPI", "nets": ["SCK"]}],
            "corridors": [{"id": "c1", "group": "g1", "layer": "F.Cu", "status": "approved"}]});
        let mut d_ready = data(&ready_plan, &[], true);
        d_ready["on"] = json!(true);
        d_ready["guide"] = build_guide(&d_ready);
        assert_eq!((d_ready["guide"]["stage"].as_u64(), d_ready["guide"]["phase"].as_str(), d_ready["guide"]["actor"].as_str()), (Some(3), Some("ready"), Some("agent")));

        // Paused after Stop routing
        let mut d_paused = d_ready.clone();
        d_paused["paused"] = json!(true);
        d_paused["guide"] = build_guide(&d_paused);
        assert_eq!((d_paused["guide"]["phase"].as_str(), d_paused["guide"]["primary_action"].as_str(), d_paused["guide"]["badge_label"].as_str()), (Some("paused"), Some("resume"), Some("Paused")));

        // Active routing mid-plan respects corridor order + gates stop on !live
        let routing_plan = json!({"layers": [{"layer": "In1.Cu", "role": "signal", "status": "approved"}],
            "groups": [{"id": "g1", "name": "DDR DQ0-7", "nets": ["D0", "D1"]}],
            "corridors": [
                {"id": "c1", "group": "g1", "layer": "In1.Cu", "status": "routed", "order": 1},
                {"id": "c3", "group": "g1", "layer": "In1.Cu", "status": "approved", "order": 3},
                {"id": "c2", "group": "g1", "layer": "In1.Cu", "status": "routing", "order": 2, "progress": {"routed": 5, "total": 8}}
            ]});
        let mut d_rt = data(&routing_plan, &[], true);
        d_rt["on"] = json!(true);
        d_rt["guide"] = build_guide(&d_rt);
        assert_eq!((d_rt["guide"]["stage"].as_u64(), d_rt["guide"]["phase"].as_str(), d_rt["guide"]["primary_action"].as_str()), (Some(3), Some("routing"), Some("stop")));
        assert_eq!(d_rt["guide"]["active_item"]["step"], 2, "step follows corridor order");
        assert_eq!(d_rt["guide"]["active_item"]["steps"], 3);
        assert_eq!(d_rt["layers"][0]["items"][2]["state_label"], "Routing 5/8");
        d_rt["live"] = json!(false);
        d_rt["guide"] = build_guide(&d_rt);
        assert_eq!(d_rt["guide"]["primary_action"], "", "offline saved routing snapshot does not promise live Stop");
        assert_eq!(d_rt["guide"]["actor_label"], "Was routing when saved");
        d_rt["paused"] = json!(true);
        d_rt["guide"] = build_guide(&d_rt);
        assert_eq!(d_rt["guide"]["phase"], "paused", "paused offline routing snapshot enters paused phase");

        // Routed -> Verify, Verified -> Done
        let routed_plan = json!({"corridors": [{"id": "c1", "group": "g1", "layer": "F.Cu", "status": "routed"}]});
        let mut d_rtd = data(&routed_plan, &[], true);
        d_rtd["on"] = json!(true);
        d_rtd["guide"] = build_guide(&d_rtd);
        assert_eq!((d_rtd["guide"]["stage"].as_u64(), d_rtd["guide"]["phase"].as_str(), d_rtd["guide"]["primary_action"].as_str()), (Some(4), Some("routed"), Some("verify")));

        let ver_plan = json!({"corridors": [{"id": "c1", "group": "g1", "layer": "F.Cu", "status": "verified"}]});
        let mut d_ver = data(&ver_plan, &[], true);
        d_ver["on"] = json!(true);
        d_ver["guide"] = build_guide(&d_ver);
        assert_eq!((d_ver["guide"]["stage"].as_u64(), d_ver["guide"]["phase"].as_str(), d_ver["guide"]["actor"].as_str()), (Some(4), Some("verified"), Some("done")));

        // Blocked (derived problem_count) -> can_approve is FALSE; Failed -> can_approve is TRUE
        let blocked_plan = json!({
            "corridors": [
                {"id": "c1", "group": "g1", "layer": "F.Cu", "status": "approved"},
                {"id": "c2", "group": "g1", "layer": "F.Cu", "status": "failed"}
            ],
            "derived": {"items": {"c1": {"problem_count": 2}}}
        });
        let mut d_blk = data(&blocked_plan, &[], true);
        d_blk["on"] = json!(true);
        d_blk["guide"] = build_guide(&d_blk);
        assert_eq!((d_blk["guide"]["phase"].as_str(), d_blk["guide"]["primary_action"].as_str()), (Some("blocked"), Some("inspect_blocker")));
        assert_eq!(d_blk["layers"][0]["items"][0]["problems"], 2);
        assert_eq!(d_blk["layers"][0]["items"][0]["state_label"], "Blocked (2 issues)");
        assert_eq!(d_blk["layers"][0]["items"][0]["can_approve"], false, "blocked items require fixing geometry/DRC, not blind re-approve");
        assert_eq!(d_blk["layers"][0]["items"][1]["can_approve"], true, "failed items can be re-approved to retry");

        // Rejected -> redo + can_approve recovery
        let rej_plan = json!({"corridors": [{"id": "c1", "group": "g1", "layer": "F.Cu", "status": "rejected"}]});
        let mut d_rej = data(&rej_plan, &[], true);
        d_rej["on"] = json!(true);
        d_rej["guide"] = build_guide(&d_rej);
        assert_eq!((d_rej["guide"]["phase"].as_str(), d_rej["guide"]["primary_action"].as_str()), (Some("rejected"), Some("redo")));
        assert_eq!(d_rej["layers"][0]["items"][0]["can_approve"], true, "rejected items can be re-approved");

        // Mode note when plan exists but switch is off
        d_wait["on"] = json!(false);
        d_wait["guide"] = build_guide(&d_wait);
        assert!(!d_wait["guide"]["mode_note"].as_str().unwrap_or("").is_empty());
    }
}
