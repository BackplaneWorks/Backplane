//! Check the current multiboard file independently of the hub before opening it in Backplane-eCAD.
#[path = "../../../multiboard.rs"]
#[allow(dead_code)]
mod multiboard;
pub(super) use multiboard::Block;
#[cfg(feature = "kicad-blood")]
pub(super) use multiboard::fs_read;
#[cfg(all(test, feature = "kicad-blood"))]
use multiboard::{tree, Node, known, PINS, LINKS};
use std::path::Path;

#[cfg_attr(not(feature = "kicad-blood"), allow(dead_code))]
pub fn path_unsafe(root: Option<&Path>, file: &Path) -> bool {
    root.is_none_or(|r| multiboard::checked_file(r, file).is_err())
}

/// Return the verified contents for this open, or refuse the view. No root,
/// unknown extension, read errors and malformed files all fail closed.
#[cfg_attr(not(feature = "kicad-blood"), allow(dead_code))]
pub fn inspect(root: Option<&Path>, file: &Path) -> Result<String, Block> {
    let kind = file.extension().and_then(|e| e.to_str()).ok_or(Block::Unsafe)?;
    multiboard::checked_read(root.ok_or(Block::Unsafe)?, file, kind)
}

#[cfg(test)]
mod tests {
    use super::{inspect, multiboard, Block};
    fn newer(text: &str) -> bool {
        multiboard::tree(text).map_or(true, |x| multiboard::more(&x))
    }
    fn unsafe_refs(root: Option<&Path>, file: &Path, text: &str) -> bool {
        let kind = file.extension().unwrap().to_str().unwrap();
        multiboard::check_text(root.unwrap(), file, kind, text).is_err()
    }
    use std::path::Path;
    const SCH: &str = r#"(kicad_mbsch (version 20261208) (generator "g") (title "A \"b\" (c)") (assembly "s.kicad_mbasm")
        (module "m" (title "M") (project "m.kicad_pro") (schematic "m.kicad_sch") (pcb "m.kicad_pcb") (source_hash "9") (at 1 -2.5) (size 3 4) (board_size 1 2 1.6)
            (entry "J1" (value "v") (footprint "a:b") (side "top") (pcb_at 1 2 90 6) (pin "1" "P" "+3V3" power_in 0 0) (pin "2" "P" "" passive 0 2.54)) (entry "J2"))
        (connection "c" (label "L") (type wire) (from "m" "J1") (to "n" "J1") (cable_length 12) (wire_gauge "AWG 24")
            (pin_map "1" "2" (from_net "A") (to_net "B") (system_net "C") (swapped no)) (pin_map "2" "1" (from_net "") (to_net "") (system_net "") (swapped yes))))"#;
    const ASM: &str = r#"(kicad_mbasm (version 1) (generator "g") (name "n") (schematic "s.kicad_mbsch")
        (board_instance "a" (module "m") (pcb "m.kicad_pcb") (fixed yes) (translation 1 2 3.5) (rotation 10 20 90)) (board_instance "b" (module "m") (pcb "m.kicad_pcb"))
        (connector_mate "x" (from "a" "J1") (to "b" "J1") (standoff 10.0) (offset 1 -2) (flip yes) (rotate 90)))"#;

    #[test] fn a_file_of_todays_kicad_has_nothing_more() {
        assert!(!newer(SCH) && !newer(ASM));
        for other in ["", "(kicad_pcb (version 1))", "(kicad_mbsch (harness 1)", "(kicad_mbsch) (more)", "word"] { assert!(newer(other), "cannot verify {other}") }
    }
    #[test] fn a_file_nested_without_end_is_not_opened_and_ends_nothing() {
        let deep = |n: usize| format!("(kicad_mbsch {}{})", "(module ".repeat(n), ")".repeat(n));
        assert!(newer(&deep(1_000_000)) && newer(&"(".repeat(1_000_000)) && newer(&deep(64)));
        assert!(newer("(kicad_pcb (a (b (c (d (e))))))"));
    }
    /// Whatever the table calls known, the editor in this build reads and writes: a later one that drops a list fails here, not in someone's file.
    #[cfg(feature = "kicad-blood")]
    #[test] fn the_editor_keeps_all_that_the_table_knows() {
        use kicad_blood_gpui::editors::multiboard as mb;
        use super::{known, tree, Node};
        /// A list as text, its lists in one order (the editor has its own) and its numbers by value.
        fn same(x: &Node) -> String {
            match x {
                Node::Word(w) => w.parse::<f64>().map_or_else(|_| format!("{w:?}"), |n| format!("{n:?}")),
                Node::List(v) => {
                    let (mut lists, words): (Vec<_>, Vec<_>) = v.iter().partition(|n| matches!(n, Node::List(_)));
                    let mut of: Vec<String> = lists.drain(..).map(same).collect(); of.sort();
                    format!("({} {})", words.into_iter().map(same).collect::<Vec<_>>().join(" "), of.join(" "))
                }
            }
        }
        fn names(x: &Node, all: &mut Vec<(String, String)>) {
            if let Node::List(v) = x { for c in v.iter().filter(|c| matches!(c, Node::List(_))) { all.push((x.name().into(), c.name().into())); names(c, all); } }
        }
        // the parts with every list, and with a value that is not the one an editor would fill in
        let sch = SCH.replace(r#" (entry "J2")"#, ""); let asm = ASM.replace(r#" (board_instance "b" (module "m") (pcb "m.kicad_pcb"))"#, "");
        assert!(sch != SCH && asm != ASM);
        let mut seen = vec![];
        for (was, now) in [(&sch, mb::read_schematic(&sch).unwrap().to_sexpr_text()), (&asm, mb::read_assembly(&asm).unwrap().to_sexpr_text())] {
            let (a, b) = (tree(was).unwrap(), tree(&now).unwrap());
            assert_eq!(same(&a), same(&b), "{now}");
            assert!(!newer(&now), "what it writes itself: {now}");
            names(&a, &mut seen);
        }
        for list in ["kicad_mbsch", "module", "entry", "connection", "pin_map", "kicad_mbasm", "board_instance", "connector_mate"] {
            for part in known(list) { assert!(seen.iter().any(|(l, p)| l == list && p == part), "the samples have no {part} in {list}"); }
        }
        // a kind it does not know becomes its usual one
        for k in super::PINS { assert_eq!(mb::normalize_pin_kind(k) == mb::normalize_pin_kind("?"), k == "passive", "{k}"); }
        for k in super::LINKS { assert_eq!(mb::normalize_link_kind(k), k); }
    }
    #[test] fn a_part_that_would_be_left_out_is_seen_wherever_it_stands() {
        let put = |s: &str, at: &str, with: &str| { assert_eq!(s.matches(at).count(), 1, "{at}"); let t = s.replace(at, with); assert!(newer(&t), "{with}") };
        put(SCH, r#"(title "M")"#, r#"(title "M") (harness "h" (length 2))"#);
        put(SCH, r#"(assembly "s.kicad_mbasm")"#, r#"(assembly "s.kicad_mbasm") (assembly "t.kicad_mbasm")"#);
        put(SCH, "(at 1 -2.5)", "(at 1 -2.5 90)");
        put(SCH, "(at 1 -2.5)", "(at 1in -2.5)");
        put(SCH, r#"(pcb "m.kicad_pcb")"#, r#"(pcb "m.kicad_pcb") (pcb "o.kicad_pcb")"#);
        put(SCH, r#"(entry "J2")"#, r#"(entry "J2" locked)"#);
        put(SCH, "power_in 0 0", "optical 0 0");
        put(SCH, "power_in 0 0", "power_in 0 0 (length 3)");
        put(SCH, "(type wire)", "(type fibre)");
        put(SCH, r#"(from "m" "J1")"#, r#"(from "m" "J1" "A")"#);
        put(SCH, "(swapped no)", "(swapped twisted)");
        put(ASM, "(fixed yes)", "(fixed axis)");
        put(ASM, "(standoff 10.0)", "(standoff 10.0 (tolerance 0.1))");
        put(ASM, "(rotation 10 20 90)", "(rotation 10 20 90) (scale 1)");
        assert!(newer(r#"(kicad_mbasm (board_instance "a" (module "m" (title "t"))))"#) && newer(r#"(kicad_mbasm (board_instance "a" (module "m") (module "n")))"#));
    }
    /// Compare against Backplane-eCAD's real readers without constructing a
    /// view or performing any I/O on the parsed paths.
    #[cfg(feature = "kicad-blood")]
    #[test] fn f020_multiboard_words_match_the_pinned_editor() {
        use kicad_blood_gpui::editors::multiboard as mb;
        for (kind, child) in [("kicad_mbasm", "board_instance"), ("kicad_mbsch", "module")] {
            let read = |text: &str| if kind == "kicad_mbasm" {
                mb::read_assembly(text).unwrap().instances.remove(0).pcb
            } else {
                mb::read_schematic(text).unwrap().modules.remove(0).pcb
            };
            for raw in [r#""a\tb\nc\\d\"e""#, "a#b;c", "a\u{a0}b", r#""\t//placeholder.invalid/share/a""#] {
                let text = format!("; )\n({kind} ({child} a # (pcb other)\n (\"pcb\" {raw})))");
                let tree = multiboard::tree(&text).unwrap();
                assert_eq!(tree.all(child).next().unwrap().attr("pcb"), read(&text));
                let extra = format!("{text} ()");
                assert_eq!(read(&extra), read(&text));
                assert!(multiboard::tree(&extra).is_err());
            }
        }
    }

    #[test] fn f020_inspect_requires_a_readable_complete_file_of_the_requested_kind() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (kind, child) in [("kicad_mbasm", "board_instance"), ("kicad_mbsch", "module")] {
            let file = root.join(format!("test.{kind}"));
            let guard = || inspect(Some(root), &file);
            assert_eq!(guard(), Err(Block::Unsafe));
            std::fs::write(&file, b"\xff").unwrap();
            assert_eq!(guard(), Err(Block::Unsafe));
            let padded = multiboard::oversized(kind);
            std::fs::write(&file, &padded[..multiboard::MAX_BYTES]).unwrap();
            assert_eq!(guard().map(|text| text.len()), Ok(multiboard::MAX_BYTES));
            std::fs::write(&file, padded).unwrap();
            assert!(matches!(guard(), Err(Block::Unsafe)));
            for bad in multiboard::rejected_samples(kind, child) {
                std::fs::write(&file, &bad).unwrap();
                assert!(guard().is_err(), "{bad}");
            }
            let good = format!("# )\n({kind} ; \"\n ({child} a (pcb \"boards/main.kicad_pcb\"))) ; end");
            std::fs::write(&file, &good).unwrap();
            assert_eq!(guard(), Ok(good));
            assert_eq!(inspect(None, &file), Err(Block::Unsafe));
        }
        let asm = root.join("s.kicad_mbasm");
        let sch = root.join("s.kicad_mbsch");
        std::fs::write(&asm, ASM).unwrap();
        assert_eq!(inspect(Some(root), &asm), Err(Block::Unsafe));
        for bad in [ASM, "(kicad_mbsch) ()", "(kicad_mbsch"] {
            std::fs::write(&sch, bad).unwrap();
            assert!(inspect(Some(root), &sch).is_err());
            assert!(inspect(Some(root), &asm).is_err());
        }
        std::fs::write(&sch, SCH).unwrap();
        assert_eq!(inspect(Some(root), &sch).unwrap(), SCH);
        assert_eq!(inspect(Some(root), &asm).unwrap(), ASM);
    }

    #[test] fn unsafe_refs_blocks_unc_device_and_outside_paths_in_system_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let sch = root.join("sub/sys.kicad_mbsch");
        let asm = root.join("sub/sys.kicad_mbasm");
        assert!(!unsafe_refs(Some(&root), &sch, SCH));
        std::fs::write(root.join("sub/s.kicad_mbsch"), SCH).unwrap();
        assert!(!unsafe_refs(Some(&root), &asm, ASM));
        assert!(!unsafe_refs(Some(&root), &sch, r#"(kicad_mbsch (module "m" (pcb "../main/m.kicad_pcb")))"#));
        for bad in [
            r#"(kicad_mbsch (assembly "//attacker.example/s/a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (assembly "\\\\attacker.example\\s\\a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (assembly "\\\\?\\C:\\proj\\a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (assembly "\\\\.\\pipe\\bp"))"#,
            r#"(kicad_mbsch (assembly "../../outside/a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (module "m" (pcb "//attacker.example/s/b.kicad_pcb")))"#,
            r#"(kicad_mbsch (module "m" (project "\\\\attacker.example\\s\\b.kicad_pro")))"#,
            r#"(kicad_mbsch (module "m" (schematic "//attacker.example/s/b.kicad_sch")))"#,
            r#"(kicad_mbsch (module "m" (pcb "C:\\Windows\\win.ini")))"#,
            r#"(kicad_mbsch (module "m" (pcb "C:rel\\b.kicad_pcb")))"#,
            r#"(kicad_mbsch (module "m" (pcb "/etc/passwd")))"#,
            r#"(kicad_mbasm (schematic "//attacker.example/s/s.kicad_mbsch"))"#,
            r#"(kicad_mbasm (board_instance "b" (pcb "\\\\attacker.example\\s\\b.kicad_pcb")))"#,
            r#"(kicad_mbasm (board_instance "b" (pcb "../../outside/b.kicad_pcb")))"#,
        ] {
            let file = if bad.starts_with("(kicad_mbasm") { &asm } else { &sch };
            assert!(unsafe_refs(Some(&root), file, bad), "expected unsafe_refs for {bad}");
        }
        // Assembly linking an in-project schematic that itself contains a UNC reference must be rejected.
        std::fs::write(&sch, r#"(kicad_mbsch (module "m" (pcb "//attacker.example/s/b.kicad_pcb")))"#).unwrap();
        let asm_linking_bad_sch = r#"(kicad_mbasm (schematic "sys.kicad_mbsch") (board_instance "b" (pcb "m.kicad_pcb")))"#;
        assert!(unsafe_refs(Some(&root), &asm, asm_linking_bad_sch));
        assert!(super::path_unsafe(Some(&root), Path::new("//attacker.example/s/a.kicad_mbsch")));
        assert!(super::path_unsafe(Some(&root), Path::new(r"\\?\C:\proj\a.kicad_mbsch")));
        assert!(super::path_unsafe(Some(&root), Path::new("/etc/passwd")));
        assert!(!super::path_unsafe(Some(&root), &sch));
        #[cfg(unix)]
        {
            let ext = dir.path().join("outside");
            std::fs::create_dir_all(&ext).unwrap();
            std::os::unix::fs::symlink(&ext, root.join("sub/escape")).unwrap();
            assert!(unsafe_refs(Some(&root), &sch, r#"(kicad_mbsch (module "m" (pcb "escape/b.kicad_pcb")))"#));
            assert!(super::path_unsafe(Some(&root), &root.join("sub/escape/sys.kicad_mbsch")));
            assert!(unsafe_refs(Some(&root), &asm, "(kicad_mbasm (board_instance a (pcb escape/../a)))"));
            std::os::unix::fs::symlink(ext.join("sys.kicad_mbasm"), &asm).unwrap();
            assert!(unsafe_refs(Some(&root), &sch, "(kicad_mbsch)"), "implicit assembly sibling");
            std::fs::remove_file(&asm).unwrap();
            // Absolute symlink targeting an unresolved root alias (e.g. macOS `/var/...` -> `/private/var/...`) must stay allowed.
            let alias_root = dir.path().join("alias_project");
            std::os::unix::fs::symlink(&root, &alias_root).unwrap();
            std::os::unix::fs::symlink(alias_root.join("sub"), root.join("sub/abs_in")).unwrap();
            let aliased_sch = alias_root.join("sub/sys.kicad_mbsch");
            assert!(!unsafe_refs(Some(&alias_root), &aliased_sch, r#"(kicad_mbsch (module "m" (pcb "abs_in/b.kicad_pcb")))"#));
        }
    }
}
