//! Ephemeral activity only. Never forward raw tool input, scripts, paths
//! outside the project, or tool results to a viewer.
use crate::{
    files::kicad::xprobe,
    hub::{now_ms, Hub},
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, sync::Arc};

#[derive(Default)]
struct Targets {
    refs: BTreeSet<String>,
    nets: BTreeSet<String>,
    entities: BTreeSet<String>,
    bounds: Option<[f64; 4]>,
    moving: bool,
    routing: bool,
    visited: usize,
}
fn add(set: &mut BTreeSet<String>, v: &Value) {
    if set.len() >= 64 {
        return;
    }
    if let Some(s) = v.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && !s.contains(['\n', '\r', '\0', '\\'])
            && !s.contains("://")
            && !s.contains("/home/")
            && !s.contains("/Users/")
    }) {
        set.insert(s.to_owned());
    }
}
impl Targets {
    fn include(&mut self, x: f64, y: f64) {
        if x.abs() < 1e6 && y.abs() < 1e6 {
            let b = self.bounds.get_or_insert([x, y, x, y]);
            *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    fn scan(&mut self, k: &str, v: &Value, depth: u8, mm: bool) {
        if depth > 12 || self.visited >= 4096 {
            return;
        }
        self.visited += 1;
        self.moving |= k == "move";
        self.routing |= matches!(k, "track" | "via" | "route" | "wire" | "route_tracks");
        if let Some(o) = v.as_object() {
            if k == "reference_field" {
                for pointer in ["/text/text/text", "/text/text"] {
                    if let Some(r) = v
                        .pointer(pointer)
                        .filter(|r| r.as_str().is_some_and(xprobe::is_reference))
                    {
                        add(&mut self.refs, r);
                    }
                }
                return;
            }
            if matches!(k, "position" | "start" | "end" | "mid") {
                let nm = |n: &Value| {
                    n.as_f64()
                        .or_else(|| n.as_str()?.parse::<f64>().ok())
                        .map(|n| n / 1e6)
                };
                if let (Some(x), Some(y)) = (nm(&v["x_nm"]), nm(&v["y_nm"])) {
                    self.include(x, y);
                }
            }
            if matches!(k, "net" | "reference") {
                add(
                    if k == "net" {
                        &mut self.nets
                    } else {
                        &mut self.refs
                    },
                    &v["name"],
                );
            }
            for (key, val) in o {
                if self.visited >= 4096 {
                    break;
                }
                self.scan(key, val, depth + 1, mm && key != "ipc")
            }
        } else if let Some(arr) = v.as_array() {
            if mm
                && matches!(
                    k,
                    "at" | "from" | "to" | "start" | "end" | "points" | "pts" | "center"
                )
                && arr.len() >= 2
            {
                if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                    self.include(x, y);
                    return;
                }
            }
            for x in arr {
                if self.visited >= 4096 {
                    break;
                }
                self.scan(k, x, depth + 1, mm)
            }
        } else {
            match k {
                "move" | "set" | "delete" | "flip" | "ref" | "refs" | "reference"
                | "references" | "symbol" | "footprint" => {
                    if v.as_str().is_some_and(xprobe::is_reference) {
                        add(&mut self.refs, v)
                    }
                }
                "pin" | "pins" => {
                    if let Some((r, _)) = v.as_str().and_then(|s| s.split_once('.')) {
                        if xprobe::is_reference(r) {
                            add(&mut self.refs, &json!(r))
                        }
                    }
                }
                "net" | "nets" | "net_name" => add(&mut self.nets, v),
                "face" | "faces" | "face_id" | "face_ids" | "body" | "bodies" | "body_id"
                | "body_ids" | "edge" | "edges" | "edge_id" | "edge_ids" | "entity_id"
                | "target_body" => {
                    if let Some(n) = v.as_u64() {
                        add(&mut self.entities, &json!(n.to_string()))
                    } else {
                        add(&mut self.entities, v)
                    }
                }
                _ => {}
            }
        }
    }
}

fn describe(tool: &str, a: &Value, file: &str, editing: bool) -> Value {
    let mech = tool.starts_with("solidcraft_");
    let kind = if mech {
        "mech"
    } else if file.ends_with(".kicad_sch")
        || a["show"] == "schematic"
        || a.pointer("/message/header/document/type")
            .and_then(Value::as_str)
            == Some("DOCTYPE_SCHEMATIC")
    {
        "schematic"
    } else {
        "board"
    };
    let mut targets = Targets::default();
    targets.scan("", a, 0, tool == "kicad_edit");
    let (phase, action) = if tool == "kicad_select" {
        ("select", "Selecting")
    } else if !editing {
        ("inspect", "Inspecting")
    } else if targets.moving {
        ("move", "Moving")
    } else if targets.routing {
        ("route", "Routing")
    } else if mech
        && (tool.contains("fillet") || a["command"].as_str().is_some_and(|s| s.contains("fillet")))
    {
        ("edit", "Filleting")
    } else {
        ("edit", "Editing")
    };
    let object = targets
        .refs
        .first()
        .or(targets.nets.first())
        .or(targets.entities.first())
        .map(String::as_str)
        .unwrap_or(if mech { "model" } else { kind });
    let mut summary = format!("{action} {}", object.chars().take(48).collect::<String>());
    if let Some([x, y, u, v]) = targets.bounds {
        if phase == "move" && x == u && y == v {
            summary.push_str(&format!(" ({x:.2}, {y:.2} mm)"));
        }
    }
    json!({"kind":kind,"path":file,"summary":summary,"phase":phase,"target_refs":targets.refs,"target_nets":targets.nets,
        "target_faces_or_bodies":targets.entities,"focus_bbox_mm":targets.bounds.map(|b|b.to_vec()).unwrap_or_default(),"ttl_ms":4500})
}

// A long tool keeps its highlight alive. Cancellation (including an agent
// disconnect) drops the task, and the final highlight expires on the phone.
pub(crate) struct Presence(tokio::task::JoinHandle<()>);
impl Drop for Presence {
    fn drop(&mut self) {
        self.0.abort()
    }
}
pub(crate) async fn begin(
    hub: &Arc<Hub>,
    thread: &str,
    tool: &str,
    a: &Value,
    file: &str,
    editing: bool,
) -> Option<Presence> {
    if hub.frames.receiver_count() == 0 {
        return None;
    }
    let (rel, label) = {
        let model = hub.model().await;
        let th = model.threads.get(thread)?;
        let project = model.projects.get(&th.project)?;
        let f = Path::new(file);
        let rel = if !f.is_absolute() {
            Some(f)
        } else {
            [&project.root, &th.worktree]
                .into_iter()
                .filter(|s| !s.is_empty())
                .filter_map(|s| f.strip_prefix(s).ok())
                .min_by_key(|s| s.as_os_str().len())
        };
        let relative = rel
            .filter(|p| {
                p.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
            })
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        (relative, th.provider.clone())
    };
    let mut activity = describe(tool, a, &rel, editing);
    activity["label"] = json!(if label.is_empty() { "Agent" } else { &label });
    activity["thread_id"] = json!(thread);
    let mut event = json!({"t":"viewer.agent_activity","thread":thread,"activity":activity});
    let tx = hub.frames.clone();
    event["activity"]["updated_at"] = json!(now_ms());
    let _ = tx.send(event.clone());
    Some(Presence(tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
            event["activity"]["updated_at"] = json!(now_ms());
            if tx.send(event.clone()).is_err() {
                break;
            }
        }
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_activity_has_no_raw_code_or_message() {
        let a = describe(
            "kicad_edit",
            &json!({"message":"private","ops":[{"move":["U3","C1"],"to":[2,3]},{"move":"U3","to":[4,1]}]}),
            "board.kicad_pcb",
            true,
        );
        assert_eq!(a["target_refs"], json!(["C1", "U3"]));
        assert_eq!(a["focus_bbox_mm"], json!([2., 1., 4., 3.]));
        assert_eq!(a["phase"], "move");
        assert!(!a.to_string().contains("private"));
        let b = describe(
            "solidcraft_execute",
            &json!({"command":"feature.fillet","params":{"faces":["F12"],"body":"B1"},"script":"private"}),
            "mech/case.sc",
            true,
        );
        assert_eq!(b["kind"], "mech");
        assert_eq!(b["target_faces_or_bodies"], json!(["B1", "F12"]));
        assert!(!b.to_string().contains("private"));
    }
    #[test]
    fn selection_ipc_targets_in_document_units() {
        let a = describe(
            "kicad_ipc",
            &json!({"message":{"items":[{"position":{"x_nm":"1450000","y_nm":-2000000},"reference_field":{"text":{"text":{"text":"R7"}}}}]}}),
            "a.kicad_pcb",
            true,
        );
        assert_eq!(a["focus_bbox_mm"], json!([1.45, -2., 1.45, -2.]));
        assert_eq!(a["target_refs"], json!(["R7"]));
    }
    #[test]
    fn selection_activity_distinguishes_routes_reads_and_probes() {
        let a = describe(
            "kicad_edit",
            &json!({"ops":[{"add":[{"track":{"net":"GND","from":[2,3],"to":[4,5]}}]}]}),
            "board.kicad_pcb",
            true,
        );
        assert_eq!(a["phase"], "route");
        assert_eq!(a["target_nets"], json!(["GND"]));
        let b = describe(
            "kicad_ipc",
            &json!({"message":{"items":[{"reference":"R2","at":[100000,0]}]}}),
            "a.kicad_sch",
            false,
        );
        assert_eq!(b["kind"], "schematic");
        assert_eq!(b["phase"], "inspect");
        assert_eq!(b["focus_bbox_mm"], json!([]));
        let c = describe(
            "kicad_select",
            &json!({"pins":["U3.7"],"references":["R7"]}),
            "",
            false,
        );
        assert_eq!(c["target_refs"], json!(["R7", "U3"]));
        assert_eq!(c["phase"], "select");
    }
}
