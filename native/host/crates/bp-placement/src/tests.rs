use super::*;
use serde_json::json;

const BOARD: &[u8] = br#"(kicad_pcb
(gr_rect (start 0 0)(end 20 12)(layer "Edge.Cuts"))
(footprint "ic" (layer "F.Cu")(locked yes)(transform (translate 4 6)(rotate 90)(scale 1 1))
 (property "Reference" "U1")(fp_rect (start -2 -2)(end 2 2)(layer "F.CrtYd"))
 (pad "4" smd rect (at 0 1 90)(size 1 1)(net "VDD")))
(footprint "cap" (layer "F.Cu")(at 8 6 180)(property "Reference" "C1")
 (fp_rect (start -1 -0.5)(end 1 0.5)(layer "F.CrtYd"))
 (pad "1" smd rect (at -0.5 0 180)(size 0.4 0.4)(net 2 "VDD"))
 (pad "2" smd rect (at 0.5 0 180)(size 0.4 0.4)(net "GND"))))"#;
fn demo() -> Board {
    read(
        BOARD,
        serde_json::from_value(json!({"decaps":{"C1.1":"U1.4"},"nets":{"VDD":[0.5,2]}})).unwrap(),
    )
    .unwrap()
}
#[test]
fn flipped_cap_and_weighted_area() {
    let b = demo();
    let mut x = b.original();
    let before = b.score(&x);
    assert_eq!(before["hpwl"], 3.5);
    assert_eq!(before["wire_area"], 1.75);
    assert_eq!(before["weighted_area"], 3.5);
    assert_eq!(before["wrong_way"], 1);
    x[0].q = 2;
    assert_eq!(b.score(&x)["hpwl"], 2.5);
    let result = b.solve().unwrap();
    assert_eq!(result, b.solve().unwrap());
    assert_eq!(result[1], x[1]);
    let after = b.score(&result);
    assert_eq!(after["wrong_way"], 0);
    assert!(after["decap_mean"].as_f64().unwrap() < 2.5);
    assert_eq!(after["overlaps"], json!([]));
    assert_eq!(after["boundary"], json!([]));
}
#[test]
fn sides_locks_and_keepouts() {
    let mut b = demo();
    let mut x = b.original();
    x[0].xy = x[1].xy;
    assert!(b.conflict(0, x[0], 1, x[1]));
    b.parts[0].mask = 2;
    assert!(!b.conflict(0, x[0], 1, x[1]));
    b.parts[1].keepouts.push(Obstacle {
        mask: 2,
        r: Rect(P(-1., -1.), P(1., 1.)),
    });
    assert!(b.conflict(0, x[0], 1, x[1]));
    b.obstacles.push(Obstacle {
        mask: 3,
        r: b.outline.bounds,
    });
    assert!(b.solve().is_err());
}
#[test]
fn reject_bad_constraints() {
    for v in [
        json!({"clusters":{"a":{"parts":["C1"]},"b":{"parts":["U1"]}},"flow":[["a","b"],["b","a"]]}),
        json!({"decaps":{"C1.2":"U1.4"}}),
        json!({"near":[["U1.99","C1.1",2,1]]}),
        json!({"side":{"U1":"B"}}),
        json!({"fixed":["missing"]}),
        json!({"clearance":-1}),
    ] {
        assert!(read(BOARD, serde_json::from_value(v).unwrap()).is_err());
    }
}
#[test]
fn enclosed_cutout_and_open_outline() {
    let mut edges = vec![];
    for r in [Rect(P(0., 0.), P(10., 10.)), Rect(P(4., 4.), P(5., 5.))] {
        let c = r.corners();
        for i in 0..4 {
            edges.push(Line(c[i], c[(i + 1) % 4]))
        }
    }
    let o = Outline::new(edges.clone(), 0.).unwrap();
    assert!(!o.contains(Rect(P(2., 2.), P(6., 6.))));
    assert!(o.contains(Rect(P(2., 2.), P(3., 6.))));
    assert!(!o.contains(Rect(P(-1., 2.), P(3., 6.))));
    edges.pop();
    assert!(Outline::new(edges, 0.).is_err());
}
#[test]
fn pad_crossings_follow_rotation() {
    let mut b = demo();
    let pin = |x, y| Pin {
        part: 1,
        offset: P(x, y),
    };
    b.nets.push(Net {
        pins: vec![
            Pin {
                part: 0,
                offset: P(0., 1.),
            },
            pin(2., -1.),
        ],
        width: 0.2,
        weight: 1.,
    });
    let mut x = b.original();
    assert_eq!(b.score(&x)["crossings"], 1);
    x[0].q = 2;
    assert_eq!(b.score(&x)["crossings"], 0);
}

#[test]
fn fixed_conflicts_are_never_silently_accepted() {
    let mut b = demo();
    b.parts[0].fixed = true;
    b.parts[0].xy = b.parts[1].xy;
    let poses = b.solve().unwrap();
    assert_eq!(poses, b.original());
    let score = b.score(&poses);
    assert_eq!(score["strict_geometry_pass"], false);
    assert_eq!(score["movable_conflicts"], 0);
    assert_eq!(score["overlaps"], json!([["U1", "C1"]]));
}

#[test]
fn branches_get_separate_lanes_and_rejoin() {
    let spec = serde_json::from_value(json!({
        "clusters":{"a":{"parts":[]},"b":{"parts":["U1"]},"c":{"parts":["C1"]},"d":{"parts":[]}},
        "flow":[["a","b"],["a","c"],["b","d"],["c","d"]]
    }))
    .unwrap();
    let mut parts = demo().parts;
    for p in &mut parts {
        p.fixed = false;
        p.nets.clear();
        p.rules.clear()
    }
    let b = Board::compile(parts, demo().outline, vec![], spec).unwrap();
    assert_eq!(b.parts[0].anchor, Some(P(10., 8.)));
    assert_eq!(b.parts[1].anchor, Some(P(10., 4.)));
}

#[test]
fn back_side_and_footprint_keepout_follow_pose() {
    let bytes = br#"(kicad_pcb
       (gr_circle (center 10 10)(end 20 10)(layer "Edge.Cuts"))
       (footprint "jack" (layer "B.Cu")(at 10 10 90)(property "Reference" "J1")
       (pad "1" thru_hole circle (at 1 0 90)(size 1 1)(net "VCC"))
       (zone (layer "B.Cu")(keepout (footprints not_allowed))
        (polygon (pts (xy 1 1)(xy 1 2)(xy 2 2)(xy 2 1))))))"#;
    let b = read(bytes, Spec::default()).unwrap();
    assert!(b.inside(0, b.original()[0]));
    assert!(!b.inside(
        0,
        Pose::new(P(18., 18.), 0)
    ));
    let p = &b.parts[0];
    assert_eq!(p.pads[0].offset, P(0., -1.));
    assert_eq!(p.keepouts[0].mask, 2);
    assert_eq!(p.keepouts[1].mask, 1);
    assert_eq!(
        p.keepouts[0].r.placed(Pose::new(p.xy, 1)).center(),
        P(8.5, 8.5)
    );
}

#[test]
fn reports_copper_left_after_track_removal() {
    let mut bytes = BOARD[..BOARD.len() - 1].to_vec();
    bytes.extend_from_slice(
        br#"(gr_poly (layer "F.Cu")(net "VDD")) (via (at 1 2)) (segment (net "VDD")))"#,
    );
    let b = read(&bytes, Spec::default()).unwrap();
    assert_eq!(
        b.score(&b.original())["ignored_copper"],
        json!({"gr_poly":1,"segment":1,"via":1})
    );
}

#[test]
fn parses_double_sided_hard_and_quality_specs() {
    let spec: Spec = serde_json::from_value(json!({
        "allow_flip": true,
        "two_sided_cost": 1.5,
        "side": {
            "U1": "top_only",
            "C1": {"opposite_side_of": "U1"}
        },
        "side_keepouts": [
            {"rect": [[0.0, 0.0], [2.0, 2.0]], "side": "B"}
        ],
        "height_zones": [
            {"rect": [[0.0, 0.0], [5.0, 5.0]], "side": "F", "max_height": 1.2}
        ],
        "part_heights": {"U1": 1.0, "C1": 0.6},
        "under_ic": {"C1.1": "U1.4"},
        "clusters": {
            "pwr": {"parts": ["U1", "C1"], "zone": [[0.0, 0.0], [10.0, 10.0]], "hard_zone": true}
        },
        "hard_near": [["C1.1", "U1.4", 2.5]],
        "grid": 0.25,
        "align": [{"parts": ["U1", "C1"], "axis": "row", "pitch": 2.0, "weight": 1.5}],
        "buses": [{"name": "PWR", "parts": ["U1", "C1"]}],
        "loops": [{"name": "VDD_LOOP", "parts": ["U1", "C1"], "max_perimeter": 8.0}]
    }))
    .unwrap();
    let b = read(BOARD, spec).unwrap();
    assert_eq!(b.part_count(), 2);
    assert_eq!(b.two_sided_cost, 1.5);
    assert_eq!(b.grid, Some(0.25));
    assert_eq!(b.height_zones.len(), 1);
    assert_eq!(b.side_links.len(), 2);
    assert!(b.side_links.iter().any(|l| l.under_ic && !l.same));
    assert!(b.hard_zones.iter().all(|&h| h));
    assert_eq!(b.rules.len(), 1);
    assert!(b.rules[0].hard);
    assert_eq!(b.align_groups.len(), 1);
    assert_eq!(b.buses.len(), 1);
    assert_eq!(b.loops.len(), 1);
}

#[test]
fn rejects_invalid_extended_specs() {
    for v in [
        json!({"two_sided_cost": -0.5}),
        json!({"grid": 0.0}),
        json!({"part_heights": {"C1": -1.0}}),
        json!({"height_zones": [{"rect": [[0,0],[2,2]], "side": "F", "max_height": -1.0}]}),
        json!({"side_keepouts": [{"rect": [[2,2],[0,0]], "side": "X"}]}),
        json!({"same_side": [["C1", "C1"]]}),
        json!({"hard_near": [["C1.1", "U1.4", -1.0]]}),
    ] {
        assert!(
            read(BOARD, serde_json::from_value(v.clone()).unwrap()).is_err(),
            "expected error for {v}"
        );
    }
}

#[test]
fn solve_options_defaults_are_deterministic() {
    let opts = SolveOptions::default();
    assert_eq!(opts.seed, 0);
    assert!(opts.starts >= 1);
    assert!(opts.budget_scale > 0.0);
    assert!(opts.check_unsat);
}

#[test]
fn parses_per_component_locks_and_allowed_areas() {
    // C1 starts at (8, 6), angle 180°.
    // Test composable constraints map + polygon allowed_area + pin_position + allowed_orientations.
    let spec: Spec = serde_json::from_value(json!({
        "allow_flip": true,
        "constraints": {
            "C1": {
                "lock_position": [9.0, 6.0],
                "allowed_orientations": [0.0, 180.0],
                "region": [[5.0, 2.0], [15.0, 2.0], [15.0, 10.0], [5.0, 10.0]],
                "lock_side": true
            }
        }
    }))
    .unwrap();
    let b = read(BOARD, spec).unwrap();
    let c1 = b.parts.iter().position(|p| p.name == "C1").unwrap();
    let u1 = b.parts.iter().position(|p| p.name == "U1").unwrap();
    assert!(b.position_locked(c1));
    assert_eq!(b.pinned_xy(c1), Some(P(9.0, 6.0)));
    // C1 angle=180: q=0 -> 180, q=1 -> 270, q=2 -> 0, q=3 -> 90.
    assert!(b.q_allowed(c1, 0));
    assert!(!b.q_allowed(c1, 1));
    assert!(b.q_allowed(c1, 2));
    assert!(!b.q_allowed(c1, 3));
    assert!(!b.orientation_locked(c1));
    assert_eq!(b.allowed_sides[c1], 1); // locked to F.Cu despite allow_flip=true
    assert!(b.in_allowed_area(c1, Rect(P(6.0, 3.0), P(14.0, 9.0))));
    assert!(!b.in_allowed_area(c1, Rect(P(4.0, 3.0), P(14.0, 9.0))));
    // U1 is KiCad (locked yes)
    assert!(b.is_fully_fixed(u1));

    // Also test top-level shorthands: lock_position, lock_orientation, allowed_area [x0, y0, x1, y1].
    let spec2: Spec = serde_json::from_value(json!({
        "lock_position": ["C1"],
        "lock_orientation": ["C1"],
        "allowed_area": {"C1": [6.0, 4.0, 12.0, 8.0]}
    }))
    .unwrap();
    let b2 = read(BOARD, spec2).unwrap();
    assert_eq!(b2.pinned_xy(c1), Some(P(8.0, 6.0)));
    assert!(b2.orientation_locked(c1));
    assert_eq!(b2.allowed_q_mask(c1), 1);
    assert!(b2.in_allowed_area(c1, Rect(P(7.0, 5.0), P(9.0, 7.0))));
    assert!(!b2.in_allowed_area(c1, Rect(P(5.5, 5.0), P(9.0, 7.0))));
    // Strict interior: touching boundary is rejected.
    assert!(!b2.in_allowed_area(c1, Rect(P(6.0, 5.0), P(9.0, 7.0))));

    // Explicit degree lock_orientation + repeated closing polygon vertex.
    let spec3: Spec = serde_json::from_value(json!({
        "constraints": {
            "C1": {
                "lock_orientation": 90.0,
                "region": [[5.0, 2.0], [15.0, 2.0], [15.0, 10.0], [5.0, 10.0], [5.0, 2.0]]
            }
        }
    }))
    .unwrap();
    let b3 = read(BOARD, spec3).unwrap();
    // C1 base angle=180: unflipped q=3 -> 90; flipped (-180)+90*3=90 -> q=3.
    assert_eq!(b3.allowed_q_mask_for_flip(c1, false), 1 << 3);
    assert_eq!(b3.allowed_q_mask_for_flip(c1, true), 1 << 3);

    // Self-intersecting bowtie polygon is rejected.
    let bowtie = json!({
        "allowed_area": {
            "C1": [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]]
        }
    });
    assert!(read(BOARD, serde_json::from_value(bowtie).unwrap()).is_err());

    // Conflicting side policy + lock_side intersects to 0 (preserved for UNSAT proof).
    let conflict_side: Spec = serde_json::from_value(json!({
        "side": {"C1": "bottom_only"},
        "lock_side": ["C1"]
    }))
    .unwrap();
    let bc = read(BOARD, conflict_side).unwrap();
    assert_eq!(bc.allowed_sides[c1], 0);
}

#[test]
fn thread_count_determinism_and_observer_cancel() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let b = demo();
    let o1 = SolveOptions {
        threads: Some(1),
        ..SolveOptions::default()
    };
    let o4 = SolveOptions {
        threads: Some(4),
        ..SolveOptions::default()
    };
    let r1 = b.solve_with(&o1, None);
    let r4 = b.solve_with(&o4, None);
    match (r1, r4) {
        (
            SolveOutcome::Solved { poses: p1, cost: c1, start_id: s1, .. },
            SolveOutcome::Solved { poses: p4, cost: c4, start_id: s4, .. },
        ) => {
            assert_eq!(p1, p4, "1-thread and 4-thread poses must be bit-identical");
            assert_eq!(c1, c4);
            assert_eq!(s1, s4);
        }
        other => panic!("expected Solved, got {other:?}"),
    }

    struct CancelAfterOne(AtomicUsize);
    impl SolveObserver for CancelAfterOne {
        fn on_event(&self, _board: &Board, _event: SolveEvent<'_>) -> Result<(), String> {
            if self.0.fetch_add(1, Ordering::Relaxed) >= 1 {
                Err("cancelled by test".into())
            } else {
                Ok(())
            }
        }
    }
    let obs = CancelAfterOne(AtomicUsize::new(0));
    match b.solve_with(&o1, Some(&obs)) {
        SolveOutcome::Cancelled { reason } => assert!(reason.contains("cancelled")),
        other => panic!("expected Cancelled, got {other:?}"),
    }
}

#[test]
fn end_to_end_locks_and_allowed_area_enforced_by_solver() {
    // C1 starts at (8, 6), angle 180; U1 is fixed at (4, 6).
    // 1. lock_position keeps xy at (8, 6) while allowing rotation to fix decap orientation.
    let b1 = read(
        BOARD,
        serde_json::from_value(json!({
            "decaps": {"C1.1": "U1.4"},
            "lock_position": ["C1"]
        }))
        .unwrap(),
    )
    .unwrap();
    let p1 = b1.solve().unwrap();
    let c1 = b1.parts.iter().position(|p| p.name == "C1").unwrap();
    assert_eq!(p1[c1].xy, P(8.0, 6.0));
    assert_eq!(b1.score(&p1)["wrong_way"], 0);

    // 2. lock_orientation keeps q == 0 (180°) while allowing xy to move.
    let b2 = read(
        BOARD,
        serde_json::from_value(json!({
            "decaps": {"C1.1": "U1.4"},
            "lock_orientation": ["C1"]
        }))
        .unwrap(),
    )
    .unwrap();
    let p2 = b2.solve().unwrap();
    assert_eq!(p2[c1].q, 0);
    assert_eq!(b2.score(&p2)["movable_conflicts"], 0);

    // 3. Per-component allowed_area keeps C1 strictly inside [10, 2, 18, 10].
    let b3 = read(
        BOARD,
        serde_json::from_value(json!({
            "decaps": {"C1.1": "U1.4"},
            "allowed_area": {"C1": [10.0, 2.0, 18.0, 10.0]}
        }))
        .unwrap(),
    )
    .unwrap();
    let p3 = b3.solve().unwrap();
    assert!(b3.in_allowed_area(c1, b3.rect_at(c1, p3[c1])));
    assert_eq!(b3.score(&p3)["movable_conflicts"], 0);

    // 4. Impossible allowed_area produces SolveOutcome::Unsat (not Exhausted).
    let b4 = read(
        BOARD,
        serde_json::from_value(json!({
            "allowed_area": {"C1": [10.0, 5.0, 10.5, 5.5]}
        }))
        .unwrap(),
    )
    .unwrap();
    match b4.solve_with(&SolveOptions::default(), None) {
        SolveOutcome::Unsat { certificate } => {
            assert!(!certificate.refs.is_empty());
            assert!(!certificate.relaxations.is_empty());
        }
        other => panic!("expected Unsat, got {other:?}"),
    }
}

#[test]
fn inherited_overhang_on_lock_position_is_not_a_movable_conflict() {
    // Put C1 overhanging Edge.Cuts at (19.6, 6.0) and lock its position.
    let bytes = br#"(kicad_pcb
(gr_rect (start 0 0)(end 20 12)(layer "Edge.Cuts"))
(footprint "ic" (layer "F.Cu")(locked yes)(at 4 6 0)
 (property "Reference" "U1")(fp_rect (start -2 -2)(end 2 2)(layer "F.CrtYd"))
 (pad "1" smd rect (at 0 0 0)(size 1 1)(net "VDD")))
(footprint "conn" (layer "F.Cu")(at 19.6 6 0)(property "Reference" "J1")
 (fp_rect (start -1 -1)(end 1 1)(layer "F.CrtYd"))
 (pad "1" smd rect (at 0 0 0)(size 0.5 0.5)(net "VDD"))))"#;
    let b = read(
        bytes,
        serde_json::from_value(json!({"lock_position": ["J1"]})).unwrap(),
    )
    .unwrap();
    let poses = b.solve().unwrap();
    let s = b.score(&poses);
    assert_eq!(s["movable_conflicts"], 0);
    assert_eq!(s["boundary"], json!(["J1"]));
    assert_eq!(s["strict_geometry_pass"], false);
}
