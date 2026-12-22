//! A route searches a private board model after earlier edits have been
//! committed and refilled. All writes for the route itself follow the atomic
//! decision, including automatic ripups of crossing nets and old stub trims.
use super::super::kroute as kr;
use super::*;

#[derive(Default)]
pub(super) struct Ripup {
    pub ids: Vec<Value>,
    counts: std::collections::HashMap<String, usize>,
}

impl Run<'_> {
    /// FootprintInstance omits scale. SaveDocumentToString serializes the live
    /// board into the response (no disk write) including each instance transform.
    /// Pay for one snapshot only if a footprint has an applicable routing rule.
    pub(super) async fn routing_footprints<'a>(
        &self,
        fps: &'a [Value],
    ) -> Result<Vec<(&'a Value, kr::P)>, String> {
        let mut placed: Vec<_> = fps.iter().map(|fp| (fp, kr::P(1., 1.))).collect();
        let mut wanted = std::collections::HashMap::new();
        for (index, fp) in fps.iter().enumerate() {
            if !fp["definition"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|z| {
                    z["@type"].as_str().is_some_and(|t| t.ends_with(".Zone"))
                        && (z["rule_area_settings"]["keepout_tracks"] == true
                            || z["rule_area_settings"]["keepout_vias"] == true)
                        && z["layers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|l| l.as_str().is_some_and(|l| layer_name(l).ends_with(".Cu")))
                })
            {
                continue;
            }
            let id = fp["id"]["value"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("footprint keepout has no instance UUID")?;
            if wanted.insert(id, index).is_some() {
                return Err(format!("duplicate footprint keepout UUID {id}"));
            }
        }
        if wanted.is_empty() {
            return Ok(placed);
        }
        let snapshot = self
            .c
            .call(
                &format!("{C}SaveDocumentToString"),
                json!({"document":self.doc}),
            )
            .await
            .map_err(|e| {
                format!(
                    "could not read live footprint keepout scales via SaveDocumentToString: {e}"
                )
            })?;
        let text = snapshot["contents"]
            .as_str()
            .ok_or("missing live board text for footprint keepout scales")?;
        let forms = super::super::sexpr::forms(text.as_bytes())
            .ok_or("incomplete live board text for footprint keepout scales")?;
        for raw in forms.into_iter().filter(|f| f.starts_with(b"(footprint")) {
            let fp = super::super::sexpr::parse(raw);
            let id = fp.attr("uuid");
            let Some(index) = wanted.remove(id) else {
                continue;
            };
            let transform = fp.get("transform");
            if transform.name().is_empty() && fp.get("at").name() == "at" {
                // Older board formats support only translation and rotation.
                continue;
            }
            let scale = transform.get("scale");
            let axis = |i| {
                scale
                    .arg(i)
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n > 0.)
                    .ok_or_else(|| format!("invalid live footprint keepout scale for {id}"))
            };
            placed[index].1 = kr::P(axis(0)?, axis(1)?);
        }
        if let Some(id) = wanted.keys().next() {
            return Err(format!(
                "cannot match footprint keepout {id} to its live transform"
            ));
        }
        Ok(placed)
    }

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
        self.staged_refill.all = true;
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
        keepout: Mutex<Option<Value>>,
        remove_islands: bool,
        footprint_snapshot: Option<&'static str>,
        open: bool,
    }
    fn island(left: f64, right: f64) -> Value {
        let zone = build(&json!({"zone":{"net":"DONE",
            "outline":[[left,-1],[right,-1],[right,1],[left,1]]}}))
        .unwrap()
        .remove(0);
        zone["outline"]["polygons"][0].clone()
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
                    "SaveDocumentToString" => {
                        assert_eq!(msg["document"]["board_filename"], "b.kicad_pcb");
                        json!({"contents": self.footprint_snapshot.expect("unnecessary snapshot")})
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
                            let mut items = vec![pad(0.), pad(1.), pad(4.)];
                            if self.footprint_snapshot.is_some() {
                                let zone = build(&json!({"zone":{"keepout":true,"layer":"F.Cu",
                                    "outline":[[1,-0.25],[2,-0.25],[2,0.25],[1,0.25]]}}))
                                .unwrap()
                                .remove(0);
                                items.push(zone);
                            }
                            json!({"items":[{"id":{"value":"part"},"reference_field":{"text":{"text":{"text":"U1"}}},
                                "position":to_xy(2.,3.),"orientation":{"value_degrees":90},"definition":{"items":items}}]})
                        }
                        "KOT_PCB_ZONE" => {
                            let zone = self.zone.lock().unwrap();
                            let keepout = self.keepout.lock().unwrap();
                            json!({"items":zone.iter().chain(keepout.iter()).collect::<Vec<_>>()})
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
                                assert_ne!(z["filled"], true);
                                z["filled_polygons"] = json!([{"layer":"BL_F_Cu","shapes":{}}]);
                                *self.zone.lock().unwrap() = Some(z);
                                json!({"updated_items":[{"status":{"code":"ISC_OK"}}]})
                            }
                            "RefillZones" => {
                                if let Some(z) = self.zone.lock().unwrap().as_mut() {
                                    z["filled"] = json!(true);
                                    let shapes = if self.remove_islands {
                                        json!({})
                                    } else if self.keepout.lock().unwrap().is_some() {
                                        json!({"polygons":[island(0.1,1.8),island(2.2,5.)]})
                                    } else {
                                        z["outline"].clone()
                                    };
                                    z["filled_polygons"] =
                                        json!([{"layer":"BL_F_Cu","shapes":shapes}]);
                                }
                                json!({})
                            }
                            "DeleteItems" => {
                                assert_eq!(msg["item_ids"], json!([{"value":"old"}]));
                                json!({"deleted_items":[{"status":"IDS_OK"}]})
                            }
                            "CreateItems" => {
                                if msg["items"][0]["type"] == "ZT_RULE_AREA" {
                                    let mut k = msg["items"][0].clone();
                                    k["id"] = json!({"value":"keepout"});
                                    *self.keepout.lock().unwrap() = Some(k);
                                }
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
    fn route_scales_local_keepouts_before_rotation_using_the_live_instance() {
        // Local X = 1..2. At 2x, the rotated wall crosses y=0. At 1x it is above it.
        for (contents, detour) in [
            ("(kicad_pcb (footprint A (uuid part) (at 2 3 90)))", false),
            ("(kicad_pcb (footprint A (uuid other) (transform (scale 1 1))) (footprint A (uuid \"part\") (transform (scale 2 0.8)) (model m (scale (xyz 1 1 1)))))", true),
        ] {
            let b = BoardCalls { open:true, footprint_snapshot:Some(contents), ..Default::default() };
            let r = call(&b, json!({"route":"DONE","atomic":true,"ripup":true,"vias":false}));
            assert_eq!(r["applied"],true,"{r}");
            assert_eq!(r["routed"][0]["length"].as_f64().unwrap()>4.1,detour,"{r}");
        }
    }

    #[test]
    fn route_refuses_unverifiable_keepout_transforms_before_ripup() {
        for contents in [
            "(kicad_pcb (footprint A (uuid other) (transform (scale 1 1))))",
            "(kicad_pcb (footprint A (uuid part) (transform (scale 0 1))))",
            "(kicad_pcb (footprint A (uuid part) (transform (scale 2 1)))",
        ] {
            let b = BoardCalls {
                open: true,
                footprint_snapshot: Some(contents),
                ..Default::default()
            };
            let err = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(run(
                    &b,
                    "/p/b.kicad_pcb",
                    &json!({"ops":[{"route":"DONE","ripup":true}],"check":false}),
                ))
                .unwrap_err();
            assert!(err.contains("footprint keepout"), "{err}");
            assert!(b.writes.lock().unwrap().is_empty());
        }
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
                remove_islands: true,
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
    fn pour_contact_survives_stub_trimming_after_a_footprint_swap() {
        struct Swap {
            board: BoardCalls,
            intermediate: bool,
            edits: Mutex<Vec<Value>>,
        }
        impl Call for Swap {
            fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
                Box::pin(async move {
                    let part = |x: f64| {
                        let pad = |n: &str, x: f64| {
                            json!({
                                "@type":format!("{BT}Pad"),"number":n,"type":"PT_SMD",
                                "net":{"name":"DONE"},"position":to_xy(x,100.),
                                "pad_stack":{"layers":["BL_F_Cu"],"copper_layers":[
                                    {"shape":"PSS_CIRCLE","size":to_xy(0.6,0.6)}]}
                            })
                        };
                        let mut pads = vec![pad("1", 100.), pad("2", x)];
                        if self.intermediate {
                            pads.push(pad("3", 106.));
                        }
                        json!({"@type":format!("{BT}FootprintInstance"),"id":{"value":"p"},
                            "reference_field":{"text":{"text":{"text":"U1"}}},"layer":"BL_F_Cu",
                            "position":to_xy(100.,100.),"definition":{"items":pads}})
                    };
                    match ty.rsplit('.').next().unwrap() {
                        "PlaceFootprintFromLibrary" => Ok(json!({"item":part(112.)})),
                        "GetItems" if msg["types"][0] == "KOT_PCB_FOOTPRINT" => {
                            let edits = self.edits.lock().unwrap();
                            Ok(
                                json!({"items":[edits.first().cloned().unwrap_or_else(|| part(110.))]}),
                            )
                        }
                        "GetItems" if msg["types"][0] == "KOT_PCB_TRACE" => Ok(json!({"items":[{
                            "@type":format!("{BT}Track"),"id":{"value":"old"},"net":{"name":"DONE"},
                            "layer":"BL_F_Cu","width":{"value_nm":200000},
                            "start":to_xy(110.,100.),"end":to_xy(100.,100.)}]})),
                        "UpdateItems" => {
                            let item = msg["items"][0].clone();
                            self.edits.lock().unwrap().push(item.clone());
                            Ok(json!({"updated_items":[{"status":{"code":"ISC_OK"},"item":item}]}))
                        }
                        _ => self.board.call(ty, msg).await,
                    }
                })
            }
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // Moving pad 2 to x=112 leaves the old track as the only bridge to
        // the island. A cut at pad 3 is safe only if it preserves that bridge.
        for (intermediate, left, trim) in [
            (false, 108., false),
            (true, 108., false),
            (true, 102., true),
        ] {
            let z = build(&json!({"zone":{"net":"DONE","outline":[
                [left,99.],[114.,99.],[114.,101.],[left,101.]]}}))
            .unwrap()
            .remove(0);
            let board = Swap {
                board: BoardCalls {
                    zone: Mutex::new(Some(z)),
                    ..Default::default()
                },
                intermediate,
                edits: Mutex::new(vec![]),
            };
            let out = rt
                .block_on(run(
                    &board,
                    "/p/b.kicad_pcb",
                    &json!({"check":false,"ops":[
                {"set":"U1","footprint":"Local:New"},{"route":"DONE","vias":false}]}),
                ))
                .unwrap();
            let route = &out["results"][1];
            assert_eq!(route["already_connected"], 1, "{out}");
            assert_eq!(
                route["old_stubs_trimmed"].as_u64().unwrap_or(0),
                u64::from(trim),
                "{out}"
            );
            assert!(!board
                .board
                .writes
                .lock()
                .unwrap()
                .iter()
                .any(|w| w == "DeleteItems"));
            let edits = board.edits.lock().unwrap();
            assert_eq!(edits.len(), 1 + usize::from(trim));
            if trim {
                assert_eq!(edits[1]["start"], to_xy(106., 100.));
            }
        }
    }

    #[test]
    fn dirty_pour_split_by_keepout_is_refilled_before_routing() {
        // The pad at x=0 overlaps the left edge. The original fill joins
        // all three pads. The copper-only keepout lets a track bridge the gap.
        let mut z = strip(false);
        z["copper_settings"]["net"]["name"] = json!("DONE");
        z["outline"] = json!({"polygons":[island(0.1,5.)]});
        let board = BoardCalls {
            open: true,
            zone: Mutex::new(Some(z)),
            ..Default::default()
        };
        let ops = json!([
            {"refill":true},
            {"add":{"zone":{"keepout":{"copper":true},"outline":[[1.8,-2],[2.2,-2],[2.2,2],[1.8,2]]}}},
            {"find":"zone"},
            {"route":"DONE","atomic":true,"ripup":true,"vias":false}
        ]);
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
        let result = &out["results"][3];
        assert!(
            result["routed"][0]["length"]
                .as_f64()
                .is_some_and(|n| n > 0.),
            "{out}"
        );
        let writes = board.writes.lock().unwrap();
        let ripup = writes.iter().position(|s| s == "DeleteItems").unwrap();
        assert_eq!(
            writes[..ripup]
                .iter()
                .filter(|s| *s == "RefillZones")
                .count(),
            2
        );
        assert_eq!(writes[writes.len() - 2..], ["RefillZones", "SaveDocument"]);
    }

    #[test]
    fn route_protects_edited_pour_after_automatic_refill() {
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
        assert_eq!(writes.iter().filter(|s| *s == "RefillZones").count(), 1);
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
