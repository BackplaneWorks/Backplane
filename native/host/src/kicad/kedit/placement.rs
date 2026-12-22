//! Whole-board placement. Solve against a clean snapshot off the async executor,
//! then bind the proposed poses to the live footprints before opening a commit.
use super::*;
use bp_placement::{Board, Pose, SolveObserver, SolveOptions, SolveOutcome, Spec};
use std::time::Instant;

pub(super) fn guidance(op: &Value) -> Result<Spec, String> {
    let doc = op_doc("place_board").unwrap();
    for k in op.as_object().ok_or("expected a place_board op")?.keys() {
        if k != doc.name && k != "dry_run" {
            return Err(format!("unexpected key {k} beside place_board"));
        }
    }
    if op.get("dry_run").is_some_and(|v| !v.is_boolean()) {
        return Err("dry_run must be true or false".into());
    }
    let arg = &op[doc.name];
    for key in arg
        .as_object()
        .ok_or("place_board needs a guidance object")?
        .keys()
    {
        if !doc.arg.iter().any(|k| key == k.name) {
            return Err(format!(
                "unsupported place_board key {key}. See describe place_board"
            ));
        }
    }
    let s: Spec = serde_json::from_value(arg.clone()).map_err(|e| e.to_string())?;
    if s.fixed.is_empty() {
        return Err("position and save anchors first, then list their references in fixed".into());
    }
    if s.near.is_empty()
        && s.decaps.is_empty()
        && s.pairs.is_empty()
        && !s.clusters.values().any(|c| c.parts.len() > 1)
    {
        return Err(
            "guide placement with same-net pad links (near, decaps, pairs) or functional clusters"
                .into(),
        );
    }
    Ok(s)
}

struct Deadline(Instant);
impl SolveObserver for Deadline {
    fn poll(&self) -> Result<(), String> {
        if Instant::now() >= self.0 {
            Err("placement timed out".into())
        } else {
            Ok(())
        }
    }
    fn on_event(&self, _: &Board, _: bp_placement::SolveEvent<'_>) -> Result<(), String> {
        self.poll()
    }
}

struct Proposal {
    board: Board,
    poses: Vec<Pose>,
    report: Value,
}

fn solve(bytes: &[u8], spec: Spec, deadline: Instant) -> Result<Proposal, String> {
    let board = bp_placement::read(bytes, spec)?;
    if !board.ignored_copper().is_empty() {
        return Err(format!("place_board needs an unrouted board before pours. Existing copper {:?}. Use local edits.", board.ignored_copper()));
    }
    let options = SolveOptions {
        threads: Some(2),
        ..Default::default()
    };
    let start = Instant::now();
    let poses = match board.solve_with(&options, Some(&Deadline(deadline))) {
        SolveOutcome::Solved { poses, .. } => poses,
        SolveOutcome::Unsat { certificate } => return Err(certificate.to_string()),
        SolveOutcome::Cancelled { reason } | SolveOutcome::Exhausted { reason, .. } => {
            return Err(reason)
        }
    };
    let ms = start.elapsed().as_millis();
    let score = board.score(&poses);
    if score["movable_conflicts"] != 0 {
        return Err(format!(
            "unresolved placement conflicts on movable parts ({})",
            score["movable_conflicts"]
        ));
    }
    let report = json!({
        "engine": "bp-placement", "solver_ms": ms, "footprints": board.part_count(),
        "fixed": board.footprints().filter(|f| f.fixed).count(),
        "hpwl_mm": score["hpwl"], "proximity_violations": score["proximity_violations"],
        "decap_mean_mm": score["decap_mean"], "strict_geometry_pass": score["strict_geometry_pass"],
        "overlaps": score["overlaps"], "boundary": score["boundary"],
        "clearance_or_keepout": score["clearance_or_keepout"]
    });
    Ok(Proposal {
        board,
        poses,
        report,
    })
}

impl Proposal {
    fn updates(&self, mut live: Vec<(Value, Value)>) -> Result<Vec<Value>, String> {
        if live.len() != self.board.part_count() {
            return Err("live footprint count differs from the saved board".into());
        }
        live.sort_by(|a, b| text3(&a.0["reference_field"]).cmp(text3(&b.0["reference_field"])));
        let mut updates = vec![];
        for ((mut raw, _), (input, &pose)) in live
            .into_iter()
            .zip(self.board.footprints().zip(&self.poses))
        {
            let name = input.name;
            let layer = if input.bottom { "BL_B_Cu" } else { "BL_F_Cu" };
            let angle = raw["orientation"]["value_degrees"].as_f64().unwrap_or(0.);
            let delta = (angle - input.angle + 180.).rem_euclid(360.) - 180.;
            if name != text3(&raw["reference_field"])
                || input.uuid.is_empty()
                || raw["id"]["value"] != input.uuid
                || raw["layer"] != layer
                || !close(mm(&raw["position"]["x_nm"]), input.xy.0)
                || !close(mm(&raw["position"]["y_nm"]), input.xy.1)
                || !close(delta, 0.)
            {
                return Err(format!(
                    "live footprint {name} differs from the saved board. Refresh and retry"
                ));
            }
            if pose == Pose::new(input.xy, 0) {
                continue;
            }
            if input.fixed || raw["locked"] == "LS_LOCKED" || pose.flip {
                return Err(format!(
                    "refusing to move an anchor, locked part or change sides ({name})"
                ));
            }
            let rot = (pose.angle(input.angle) + 180.).rem_euclid(360.) - 180.;
            apply("footprint", &mut raw, &json!({"at": pose.xy, "rot": rot}))?;
            updates.push(raw);
        }
        Ok(updates)
    }
}

impl Run<'_> {
    async fn placement_clean(&self) -> Result<(), String> {
        let state = self
            .c
            .call(
                &format!("{C}GetDocumentModifiedState"),
                json!({"document": self.doc}),
            )
            .await?;
        if state["state"] != "DMS_UNMODIFIED" {
            return Err(
                "place_board needs a clean saved board. Resolve any unsaved changes first".into(),
            );
        }
        Ok(())
    }

    pub(super) async fn place_board(&mut self, op: &Value) -> Result<Value, String> {
        let spec = guidance(op)?;
        self.placement_clean().await?;
        let path = self.c.routed(&self.path);
        let pro = super::super::ipc::pro_of(&path);
        let selection = || {
            super::super::coedit::person_now(&pro).unwrap_or_default()["selected"]["items"].clone()
        };
        let selected = selection();
        let bytes = self
            .c
            .saved_board(&self.path)
            .await
            .map_err(|e| format!("read saved board: {e}"))?;
        let deadline = self.deadline;
        let (bytes, proposal) = tokio::task::spawn_blocking(move || {
            let result = solve(&bytes, spec, deadline);
            (bytes, result)
        })
        .await
        .map_err(|e| format!("placement worker failed: {e}"))?;
        let proposal = proposal?;
        // Also check the editor in case its clean document predates an external file change.
        let copper = self
            .c
            .call(
                &format!("{C}GetItems"),
                json!({
                    "header": self.header(&Value::Null),
                    "types": ["KOT_PCB_TRACE", "KOT_PCB_ARC", "KOT_PCB_VIA", "KOT_PCB_ZONE"]
                }),
            )
            .await?;
        if copper["status"].as_str().is_some_and(|s| s != "IRS_OK")
            || copper["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|item| item["type"] != "ZT_RULE_AREA")
        {
            return Err("cannot verify an unrouted live board without pours".into());
        }
        let live = self.items("footprint").await?;
        let updates = proposal.updates(live)?;
        let mut out = proposal.report;
        let dry = op["dry_run"] == true;
        out["dry_run"] = json!(dry);
        out["moves"] = json!(updates.len());
        if self
            .c
            .saved_board(&self.path)
            .await
            .map_err(|e| e.to_string())?
            != bytes
        {
            return Err("saved board changed during placement. Refresh and retry".into());
        }
        self.placement_clean().await?;
        if dry {
            out["proposed"] = json!(updates
                .iter()
                .map(|r| row("footprint", r, false))
                .collect::<Vec<_>>());
        } else if !updates.is_empty() {
            if selection() != selected {
                return Err("the person's selection changed during placement. Check their selection before retrying".into());
            }
            // Standalone op. Require one result per move before committing the batch.
            let items: Vec<_> = updates
                .into_iter()
                .map(|r| slim("footprint", r, false))
                .collect();
            self.begin_update().await?;
            let response = self
                .c
                .call(
                    &format!("{C}UpdateItems"),
                    json!({
                        "header": self.header(&Value::Null), "items": items
                    }),
                )
                .await?;
            if let Some(bad) = status_bad(&response, "updated_items") {
                return Err(bad);
            }
            let replies = response["updated_items"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            if response["status"].as_str().is_some_and(|s| s != "IRS_OK")
                || replies.len() != items.len()
            {
                return Err(format!(
                    "KiCad confirmed {} of {} requested moves",
                    replies.len(),
                    items.len()
                ));
            }
            let deferred = replies
                .iter()
                .filter(|r| r["status"]["code"] == "ISC_DEFERRED")
                .count();
            if deferred > 0 {
                self.deferred += deferred;
                out["deferred"] = json!(deferred);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // In-memory snapshots only. A connector is fixed by the model, an IC by
    // KiCad. Both passives start off the board, on opposite faces.
    const BOARD: &str = r#"(kicad_pcb
        (gr_rect (start 0 0)(end 30 20)(layer "Edge.Cuts"))
        (footprint "ic"(uuid "U1")(at 10 10)(layer "F.Cu")(locked yes)(property "Reference" "U1")
          (pad "4" smd rect (at 0 0)(size 1 1)(net "V")))
        (footprint "plug"(uuid "J1")(at 2 10)(layer "F.Cu")(property "Reference" "J1")
          (pad "1" smd rect (at 0 0)(size 1 1)(net "V")))
        (footprint "cap"(uuid "C1")(at 45 10)(layer "F.Cu")(property "Reference" "C1")
          (pad "1" smd rect (at 0 0)(size 0.4 0.4)(net "V")))
        (footprint "r"(uuid "R1")(at 46 10)(layer "B.Cu")(property "Reference" "R1")
          (pad "1" smd rect (at 0 0)(size 0.4 0.4)(net "V"))))"#;

    fn op() -> Value {
        json!({"place_board":{"fixed":["J1"], "decaps":{"C1.1":"U1.4"},
            "near":[["R1.1","J1.1",2.5,2]],"clearance":0.02,"nets":{"V":[0.2,0.5]}}})
    }

    #[test]
    fn guided_placement_requires_anchors_and_guidance_and_refuses_routing() {
        for bad in [
            json!({"place_board":{"fixed":["J1"]}}),
            json!({"place_board":{"near":[["R1.1","J1.1",2,1]]}}),
            json!({"place_board":{"fixed":["J1"],"decaps":{"C1.1":"U1.4"},"allow_flip":true}}),
            json!({"place_board":op()["place_board"],"dry_run":"true"}),
            json!({"place_board":op()["place_board"],"preview":true}),
        ] {
            assert!(batch::validate_ops(&[bad], true, "").is_err());
        }
        assert!(batch::validate_ops(&[op()], false, "").is_err());
        assert!(batch::validate_ops(&[op(), json!({"move":"U1","to":[0,0]})], true, "").is_err());
        for copper in [
            "(segment (start 1 1))",
            "(arc (start 1 1))",
            "(via (at 1 1))",
            "(zone (layer \"F.Cu\"))",
        ] {
            let text = BOARD.replace("(gr_rect", &format!("{copper} (gr_rect"));
            let error = solve(text.as_bytes(), guidance(&op()).unwrap(), Instant::now())
                .err()
                .unwrap();
            assert!(error.contains("unrouted"), "{error}");
        }
    }

    #[derive(Default)]
    struct Editor {
        issue: &'static str,
        log: Mutex<Vec<(String, Value)>>,
    }

    impl Call for Editor {
        fn saved_board<'a>(&'a self, _: &'a str) -> BoardRead<'a> {
            Box::pin(async move {
                let mut bytes = BOARD.as_bytes().to_vec();
                if self.issue == "file" && self.called("GetItems") {
                    bytes.push(b' ');
                }
                Ok(bytes)
            })
        }
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
            Box::pin(async move {
                let cmd = ty.rsplit('.').next().unwrap();
                let stale = self.called("GetItems");
                self.log.lock().unwrap().push((cmd.into(), msg.clone()));
                Ok(match cmd {
                    "GetOpenDocuments" => {
                        json!({"documents":[{"type":"DOCTYPE_PCB","board_filename":"b.kicad_pcb","project":{"name":"b","path":"/p"}}]})
                    }
                    "GetDocumentModifiedState" if self.issue == "dirty" && stale => {
                        json!({"state":"DMS_MODIFIED"})
                    }
                    "GetDocumentModifiedState" => json!({"state":"DMS_UNMODIFIED"}),
                    "GetItems" if msg["types"][0] == "KOT_PCB_FOOTPRINT" => {
                        let fp = |r: &str, x: f64| {
                            json!({
                                "@type": format!("{BT}FootprintInstance"),"id":{"value":r},
                                "position": to_xy(x,10.), "layer": if r=="R1" {"BL_B_Cu"} else {"BL_F_Cu"},
                                "reference_field":{"text":{"text":{"text":r}}},
                                "locked":if r=="U1" || (self.issue=="locked" && r=="C1") {"LS_LOCKED"} else {"LS_UNLOCKED"}
                            })
                        };
                        let mut cap = fp("C1", 45.);
                        if self.issue == "identity" {
                            cap["id"]["value"] = json!("changed");
                        }
                        if self.issue == "pose" {
                            cap["position"] = to_xy(44., 10.);
                        }
                        json!({"items":[fp("U1",10.),fp("J1",2.),cap,fp("R1",46.)]})
                    }
                    "GetItems" if self.issue == "routed" => json!({"items":[{"net":{"name":"V"}}]}),
                    "GetItems" => json!({"items":[]}),
                    "BeginCommit" => json!({"id":{"value":"edit"}}),
                    "UpdateItems" if self.issue == "partial" => {
                        json!({"updated_items":[{"status":{"code":"ISC_OK"}}]})
                    }
                    "UpdateItems" => {
                        json!({"updated_items":[{"status":{"code":"ISC_OK"}},{"status":{"code":"ISC_OK"}}]})
                    }
                    "EndCommit" | "SaveDocument" => json!({}),
                    _ => return Err(format!("unexpected command {cmd}")),
                })
            })
        }
    }

    impl Editor {
        fn called(&self, cmd: &str) -> bool {
            self.log.lock().unwrap().iter().any(|(name, _)| name == cmd)
        }
        fn run(&self, dry: bool) -> Result<Value, String> {
            let mut op = op();
            op["dry_run"] = json!(dry);
            let a = json!({"ops":[op]});
            assert_eq!(writes(&a["ops"]), !dry);
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap()
                .block_on(run(self, "/p/b.kicad_pcb", &a))
        }
    }

    #[test]
    fn guided_placement_previews_and_commits_only_movable_parts_once() {
        let preview = Editor::default();
        let out = preview.run(true).unwrap();
        let result = &out["results"][0];
        assert_eq!(result["moves"], 2);
        assert_eq!(result["fixed"], 2);
        assert_eq!(result["strict_geometry_pass"], true);
        assert!(!preview.called("BeginCommit") && !preview.called("SaveDocument"));
        let apply = Editor::default();
        let applied = apply.run(false).unwrap();
        assert_eq!(applied["results"][0]["engine"], "bp-placement");
        let log = apply.log.lock().unwrap();
        let writes: Vec<_> = log
            .iter()
            .filter(|(cmd, _)| !cmd.starts_with("Get"))
            .map(|(cmd, _)| cmd.as_str())
            .collect();
        assert_eq!(
            writes,
            ["BeginCommit", "UpdateItems", "EndCommit", "SaveDocument"]
        );
        let items = &log.iter().find(|(cmd, _)| cmd == "UpdateItems").unwrap().1["items"];
        assert_eq!(items.as_array().unwrap().len(), 2);
        for (i, (name, layer)) in [("C1", "BL_F_Cu"), ("R1", "BL_B_Cu")]
            .into_iter()
            .enumerate()
        {
            assert_eq!(items[i]["id"]["value"], name);
            assert_eq!(items[i]["layer"], layer);
            assert_eq!(xy(&items[i]["position"]), result["proposed"][i]["at"]);
        }
    }

    #[test]
    fn guided_placement_rejects_stale_or_locked_inputs_and_rolls_back_partial_updates() {
        for issue in [
            "pose", "identity", "locked", "file", "dirty", "routed", "partial",
        ] {
            let editor = Editor {
                issue,
                ..Default::default()
            };
            let error = editor.run(false).unwrap_err();
            assert!(!editor.called("SaveDocument"), "{issue}: {error}");
            assert_eq!(
                editor.called("BeginCommit"),
                issue == "partial",
                "{issue}: {error}"
            );
            if issue == "partial" {
                assert!(editor
                    .log
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(cmd, msg)| cmd == "EndCommit" && msg["action"] == "CMA_DROP"));
            }
        }
    }
}
