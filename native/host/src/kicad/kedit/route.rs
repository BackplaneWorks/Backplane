//! A route searches a private board model. All IPC writes follow the atomic
//! decision, including automatic ripups of crossing nets and old stub trims.
use super::super::kroute as kr;
use super::*;

#[derive(Default)]
pub(super) struct Ripup {
    pub ids: Vec<Value>,
    counts: std::collections::HashMap<String, usize>,
}

impl Run<'_> {
    pub(super) async fn stage_ripup(
        &mut self,
        b: &mut kr::Board,
        nets: &[String],
    ) -> Result<Ripup, String> {
        let mut plan = Ripup::default();
        if !nets.is_empty() {
            for kind in ["track", "arc", "via"] {
                for (raw, _) in self.items(kind).await? {
                    if let Some(net) = raw["net"]["name"]
                        .as_str()
                        .filter(|n| nets.iter().any(|x| x == n))
                    {
                        *plan.counts.entry(net.into()).or_default() += 1;
                        plan.ids.push(raw["id"].clone());
                    }
                }
            }
            b.stage_ripup(
                &plan
                    .ids
                    .iter()
                    .filter_map(|v| v["value"].as_str())
                    .collect(),
            );
        }
        Ok(plan)
    }

    pub(super) async fn route_delete(&mut self, ids: &[Value]) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        self.begin().await?;
        self.refill_all = true;
        let response = self
            .c
            .call(
                &format!("{C}DeleteItems"),
                json!({"header":self.header(&Value::Null),"item_ids":ids}),
            )
            .await?;
        let deleted = response["deleted_items"]
            .as_array()
            .ok_or("missing route deletion results")?;
        if deleted.len() != ids.len() {
            return Err(format!(
                "KiCad returned {} deletion results for {} route items",
                deleted.len(),
                ids.len()
            ));
        }
        for d in deleted {
            match d["status"].as_str().unwrap_or("missing delete status") {
                "IDS_OK" => (),
                "IDS_DEFERRED" => self.deferred += 1,
                status => return Err(format!("route delete: {status} {}", d["id"]["value"])),
            }
        }
        Ok(())
    }
}

/// A request-level refusal can omit every item result. Never accept that as
/// successful creation after a ripup, even if no item-level status failed.
pub(super) fn check_items(response: &Value, key: &str, count: usize) -> Result<(), String> {
    if let Some(status) = response["status"].as_str().filter(|s| *s != "IRS_OK") {
        return Err(format!("route {key}: {status}"));
    }
    if let Some(bad) = status_bad(response, key) {
        return Err(bad);
    }
    let n = response[key].as_array().map_or(0, Vec::len);
    if n != count {
        return Err(format!(
            "route {key}: expected {count} results, received {n}"
        ));
    }
    Ok(())
}

impl Ripup {
    pub(super) fn skipped(
        &self,
        routed: &[Value],
        failed: &[Value],
        unrouted: &[String],
        crossing: &[String],
        budgeted: bool,
    ) -> Value {
        let mut changes = vec![];
        for (rows, status) in [(routed, "routed"), (failed, "failed")] {
            for row in rows {
                changes.push(json!({"net":row["net"],"status":status,"tracks":row["tracks"],"vias":row["vias"],"length":row["length"]}));
            }
        }
        for n in unrouted {
            changes.push(json!({"net":n,"status":"unrouted","tracks":0,"vias":0,"length":0}));
        }
        for change in &mut changes {
            let net = change["net"].as_str().unwrap_or("");
            let count = self.counts.get(net).copied().unwrap_or(0);
            let auto = crossing.iter().any(|x| x == net);
            change["ripup"] = json!(count);
            change["crossing"] = json!(auto);
        }
        json!({"atomic":true,"applied":false,"routed":[],"ripped_up":0,"failed":failed,"unrouted":unrouted,
            "budgeted":budgeted,"would_change":changes,"note":"Atomic route skipped. No copper changed."})
    }
}

/// Use the actual created KIIDs. Split junctions may add segments, so match
/// against the final CreateItems request, not the original search results.
pub(super) fn partial_ids(failed: &mut [Value], items: &[Value], response: &Value) {
    for (item, created) in items
        .iter()
        .zip(response["created_items"].as_array().into_iter().flatten())
    {
        let Some(row) = failed.iter_mut().find(|r| r["net"] == item["net"]["name"]) else {
            continue;
        };
        let Some(id) = created["item"]["id"]["value"].as_str() else {
            continue;
        };
        let length = if item["start"].is_object() {
            let dx = mm(&item["end"]["x_nm"]) - mm(&item["start"]["x_nm"]);
            let dy = mm(&item["end"]["y_nm"]) - mm(&item["start"]["y_nm"]);
            dx.hypot(dy)
        } else {
            0.
        };
        if row["partial"].is_null() {
            row["partial"] = json!([])
        }
        row["partial"].as_array_mut().unwrap().push(json!({"id":id,"length_mm":length,"kind":if item["start"].is_object(){"track"}else{"via"}}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn refused_create_does_not_allow_ripup_to_commit() {
        assert!(check_items(
            &json!({"status":"IRS_INVALID_DOCUMENT"}),
            "created_items",
            1
        )
        .is_err());
        assert!(check_items(&json!({"status":"IRS_OK"}), "created_items", 1).is_err());
    }

    // Three pads. The first two connect, the third is on the other side of
    // a wall that spans both search windows. "old" is a ripup candidate.
    #[derive(Default)]
    struct BoardCalls {
        writes: Mutex<Vec<String>>,
        zone: Mutex<Option<Value>>,
        open: bool,
    }
    fn strip(filled: bool) -> Value {
        let mut z = build(&json!({"zone":{"net":"OTHER",
            "outline":[[1.8,-10],[2.2,-10],[2.2,10],[1.8,10]]}}))
        .unwrap()
        .remove(0);
        z["id"] = json!({"value":"strip"});
        if filled {
            z["filled"] = json!(true);
            z["filled_polygons"] = json!([{"layer":"BL_F_Cu", "shapes":z["outline"]}]);
        }
        z
    }

    impl Call for BoardCalls {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
            Box::pin(async move {
                let command = ty.rsplit('.').next().unwrap();
                let pad = |x: f64| {
                    json!({"@type":format!("{BT}Pad"),"id":{"value":x.to_string()},"number":x.to_string(),
                    "net":{"name":"DONE"},"position":to_xy(x,0.),"pad_stack":{"layers":["BL_F_Cu"],"copper_layers":[{"shape":"PSS_CIRCLE","size":to_xy(0.5,0.5)}]}})
                };
                let track = |id: &str, net: &str, x: f64| {
                    json!({"id":{"value":id},"net":{"name":net},"layer":"BL_F_Cu",
                    "width":{"value_nm":"200000"},"start":to_xy(x,-10.),"end":to_xy(x,10.)})
                };
                Ok(match command {
                    "GetOpenDocuments" => {
                        json!({"documents":[{"type":"DOCTYPE_PCB","board_filename":"b.kicad_pcb","project":{"name":"b","path":"/p"}}]})
                    }
                    "GetBoardEnabledLayers" => json!({"layers":["BL_F_Cu","BL_B_Cu"]}),
                    "GetBoardDesignRules" => {
                        json!({"rules":{"constraints":{"min_clearance":{"value_nm":"150000"}}}})
                    }
                    "GetNets" => json!({"nets":[{"name":"DONE"}]}),
                    "GetNetClassForNets" => {
                        json!({"classes":{"DONE":{"board":{"track_width":{"value_nm":"200000"}}}}})
                    }
                    "GetItems" => match msg["types"][0].as_str().unwrap_or("") {
                        "KOT_PCB_FOOTPRINT" => {
                            json!({"items":[{"reference_field":{"text":{"text":{"text":"U1"}}},"definition":{"items":[pad(0.),pad(1.),pad(4.)]}}]})
                        }
                        "KOT_PCB_ZONE" => {
                            let zone = self.zone.lock().unwrap();
                            json!({"items":zone.as_slice()})
                        }
                        "KOT_PCB_TRACE" if self.open => json!({"items":[track("old","DONE",0.)]}),
                        "KOT_PCB_TRACE" => {
                            json!({"items":[track("old","DONE",0.),track("wall","OTHER",2.)]})
                        }
                        _ => json!({"items":[]}),
                    },
                    _ => {
                        self.writes.lock().unwrap().push(command.to_owned());
                        match command {
                            "BeginCommit" => json!({"id":{"value":"commit"}}),
                            "UpdateItems" => {
                                // KiCad initializes an empty per-layer PolySet when the
                                // update omits polygons, even if the filled bit was set.
                                let mut z = msg["items"][0].clone();
                                assert!(z.get("filled_polygons").is_none());
                                z["filled_polygons"] = json!([{"layer":"BL_F_Cu","shapes":{}}]);
                                *self.zone.lock().unwrap() = Some(z);
                                json!({"updated_items":[{"status":{"code":"ISC_OK"}}]})
                            }
                            "RefillZones" => {
                                // Island removal leaves no copper on this isolated strip.
                                if let Some(z) = self.zone.lock().unwrap().as_mut() {
                                    z["filled"] = json!(true);
                                    z["filled_polygons"] = json!([{"layer":"BL_F_Cu","shapes":{}}]);
                                }
                                json!({})
                            }
                            "DeleteItems" => {
                                assert_eq!(msg["item_ids"], json!([{"value":"old"}]));
                                json!({"deleted_items":[{"status":"IDS_OK"}]})
                            }
                            "CreateItems" => {
                                json!({"created_items":msg["items"].as_array().unwrap().iter().enumerate().map(|(i,_)|json!({"item":{"id":{"value":format!("new-{i}")}}})).collect::<Vec<_>>()})
                            }
                            _ => json!({}),
                        }
                    }
                })
            })
        }
    }
    fn call(board: &BoardCalls, op: Value) -> Value {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let out = rt
            .block_on(run(
                board,
                "/p/b.kicad_pcb",
                &json!({"ops":[op],"check":false}),
            ))
            .unwrap();
        out["results"][0].clone()
    }
    #[test]
    fn route_reloads_zones_after_explicit_refill() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for refill in [
            json!({"refill":true}),
            json!({"refill":[]}),
            json!({"refill":["strip"]}),
            json!({"ipc":{"type":"RefillZones","message":{"board":"$doc","zones":[]}}}),
        ] {
            let board = BoardCalls {
                open: true,
                zone: Mutex::new(Some(strip(false))),
                ..Default::default()
            };
            let ops = json!([{"find":"zone"}, refill,
                {"route":"DONE","atomic":true,"ripup":true,"vias":false}]);
            let out = rt
                .block_on(run(
                    &board,
                    "/p/b.kicad_pcb",
                    &json!({"ops":ops,"check":false}),
                ))
                .unwrap();
            assert_eq!(out["results"][2]["applied"], true, "{out}");
        }
    }

    #[test]
    fn route_protects_edited_pour_until_refill() {
        let board = BoardCalls {
            open: true,
            zone: Mutex::new(Some(strip(true))),
            ..Default::default()
        };
        let ops = json!([{"set":{"kind":"zone","net":"OTHER"},"clearance":0.25},
            {"route":"DONE","atomic":true,"ripup":true,"vias":false}]);
        let out = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run(
                &board,
                "/p/b.kicad_pcb",
                &json!({"ops":ops,"check":false}),
            ))
            .unwrap();
        let route = &out["results"][1];
        assert_eq!(route["applied"], false, "{out}");
        assert_eq!(route["failed"][0]["net"], "DONE", "{out}");
        let writes = board.writes.lock().unwrap();
        assert!(writes.iter().any(|s| s == "UpdateItems"));
        assert!(!writes
            .iter()
            .any(|s| s == "CreateItems" || s == "DeleteItems"));
        assert!(writes.iter().any(|s| s == "RefillZones"));
    }

    #[test]
    fn atomic_failure_and_budget_expiry_preserve_original_ids() {
        for budget in [0, 60] {
            let b = BoardCalls::default();
            let r = call(
                &b,
                json!({"route":"DONE","atomic":true,"ripup":true,"vias":false,"budget":budget}),
            );
            assert!(b.writes.lock().unwrap().is_empty(), "{r}");
            assert_eq!(r["applied"], false, "{r}");
            assert_eq!(r["routed"], json!([]));
            assert_eq!(r["would_change"][0]["ripup"], 1);
            if budget == 0 {
                assert_eq!(r["budget_s"], json!(0.0));
                assert_eq!(r["unrouted"], json!(["DONE"]))
            } else {
                assert_eq!(r["failed"][0]["blockers"][0]["id"], "wall", "{r}");
                assert!(r["would_change"][0]["length"].as_f64().unwrap() > 0.);
            }
        }
    }
    #[test]
    fn best_effort_reports_partial_ids_and_atomic_success_commits() {
        for open in [false, true] {
            let b = BoardCalls {
                open,
                ..Default::default()
            };
            let r = call(
                &b,
                json!({"route":"DONE","atomic":open,"ripup":true,"vias":false}),
            );
            assert_eq!(r["ripped_up"], 1, "{r}");
            assert!(b.writes.lock().unwrap().iter().any(|s| s == "CreateItems"));
            if open {
                assert_eq!(r["applied"], true, "{r}")
            } else {
                assert_eq!(r["failed"][0]["partial"][0]["id"], "new-0", "{r}");
                assert!(r["failed"][0]["partial"][0]["length_mm"].as_f64().unwrap() > 0.);
            }
        }
    }
    #[test]
    fn corridor_is_read_only() {
        let b = BoardCalls::default();
        let op = json!({"corridor":{"from":[1.,0.],"to":[2.,0.],"net":"DONE","layer":"F.Cu","gap":0.1,"width":0.1}});
        assert!(!writes(&json!([op])));
        let r = call(&b, op);
        assert!(b.writes.lock().unwrap().is_empty());
        assert_eq!(r["flanks"][1]["id"], "wall", "{r}");
    }
}
