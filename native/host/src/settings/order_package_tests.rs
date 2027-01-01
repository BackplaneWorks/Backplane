use super::*;
use crate::settings::order_placed::tests::{project, PLAIN};
use serde_json::json;

fn put(p: impl AsRef<Path>, t: &str) { let p = p.as_ref(); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap() }
/// The two-layer board `b` in `t` and its order, with one Gerber of this name.
fn order(t: &Path, gerber: &str) -> (PathBuf, Value) {
    project(t, "b", &PLAIN); let o = t.join("mfg/1"); put(o.join("b/gerbers").join(gerber), "M02*\n");
    (o, json!({"name": "Main", "kind": "pcb", "qty": 5, "assemble": 2, "options": {"layers": 2}, "files": {"gerbers": "b/gerbers", "bom": "b/bom.csv", "positions": "b/positions.csv"}}))
}

#[test] fn numbers_that_cannot_be_right_are_told_with_both_of_them() {
    let t = crate::plat::tmp::dir("pk-numbers"); let (o, p) = order(&t, "b-F_Cu.gtl");
    let said = |f: &dyn Fn(&mut Value)| { let mut p = p.clone(); f(&mut p); numbers(&t, &o, &json!({"parts": [p]})) };
    assert!(said(&|_| {}).is_empty()); assert!(said(&|p| p["assemble"] = json!(5)).is_empty(), "all of them"); assert!(said(&|p| { p["assemble"] = json!("2"); p["qty"] = json!("5"); p["options"]["layers"] = json!("2") }).is_empty(), "numbers written as text");
    assert_eq!(said(&|p| p["assemble"] = json!(50)), ["Main: assemble is 50, but qty is 5: more boards cannot be assembled than are made"]);
    assert_eq!(said(&|p| { p["files"] = json!({"gerbers": "b/gerbers"}) }), ["Main: assemble is 2, but its files name no parts list (bom) and no placement file (positions)"]);
    assert_eq!(said(&|p| p["options"]["layers"] = json!(4)), ["Main: options.layers is 4, but the saved board has 2 copper layers"]);
    // bare, no number said, and a part that is no board
    assert!(said(&|p| { p["assemble"] = json!(0); p["files"] = json!({"gerbers": "b/gerbers"}) }).is_empty()); assert!(said(&|p| { p["options"] = json!({}); p.as_object_mut().unwrap().remove("qty"); }).is_empty());
    assert!(said(&|p| { p["kind"] = json!("cnc"); p["assemble"] = json!(50) }).is_empty());
}
#[test] fn the_layers_of_files_that_are_not_the_boards_are_not_counted() {
    let t = crate::plat::tmp::dir("pk-other"); let (o, mut p) = order(&t, "panel-F_Cu.gtl"); p["options"]["layers"] = json!(4);
    assert!(numbers(&t, &o, &json!({"parts": [p]})).is_empty(), "the project's only board, and Gerbers of another name");
}
#[test] fn unsaved_edits_are_one_line() {
    let v = |n: usize| (0..n).map(|i| format!("s{i}.kicad_sch")).collect::<Vec<_>>();
    assert_eq!(unsaved_line(&[]), ""); assert_eq!(unsaved_line(&v(1)), "KiCad has changes that are not saved (s0.kicad_sch). They are not in this package.");
    assert_eq!(unsaved_line(&v(5)), "KiCad has changes that are not saved (s0.kicad_sch, s1.kicad_sch, s2.kicad_sch and 2 more). They are not in this package.");
}
