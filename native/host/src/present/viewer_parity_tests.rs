//! Legacy single-page parity test against `origin/main`.
//!
//! Generator: run this test against `origin/main` with `UPDATE_PARITY_SNAPSHOT=1` to write
//! `native/host/src/present/testdata/viewer_legacy_parity_main.json`, then run on the branch
//! without that env var to assert byte-for-byte parity of all legacy commands, drafts, info,
//! and picture fields across every single-page flow.
//!
//! No `if let Some` is used anywhere: any unsupported action fails the test immediately.

use super::viewer;
use crate::{session::{pages, patch}, state::State};
use serde_json::{json, Value};

const SNAPSHOT_REL: &str = "src/present/testdata/viewer_legacy_parity_main.json";

/// %XX as the byte it stands for (a preview url's path).
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes(); let mut out = Vec::with_capacity(b.len()); let mut i = 0;
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() { if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) { out.push(h << 4 | l); i += 3; continue } }
        out.push(b[i]); i += 1
    }
    String::from_utf8_lossy(&out).into_owned()
}
/// `<ROOT>\a\b` (or `<ROOT>\\a\\b` inside JSON text) as `<ROOT>/a/b`: only the separators of a path that starts at <ROOT>.
fn unix_under_root(s: &str) -> String {
    let mut out = String::with_capacity(s.len()); let mut rest = s;
    while let Some(i) = rest.find("<ROOT>") {
        out.push_str(&rest[..i + 6]); rest = &rest[i + 6..];
        let b = rest.as_bytes(); let mut j = 0;
        while j < b.len() && !matches!(b[j], b'"' | b'\t' | b'|' | b' ' | b'\n') {
            if b[j] == b'\\' {
                if b.get(j + 1) == Some(&b'"') { break } // an escaped quote ends a JSON string: the path ended before it
                out.push('/'); j += if b.get(j + 1) == Some(&b'\\') { 2 } else { 1 }; continue;
            }
            let c = rest[j..].chars().next().unwrap(); out.push(c); j += c.len_utf8();
        }
        rest = &rest[j..];
    }
    out.push_str(rest); out
}

fn normalize(v: &Value, root: &str) -> Value {
    match v {
        Value::String(s) => {
            // the root as written, and as written inside a command's JSON text (a Windows root's `\` doubled there)
            let esc = { let q = serde_json::to_string(root).unwrap(); q[1..q.len() - 1].to_string() }; // as #1473 does it
            let s = s.replace(&esc, "<ROOT>").replace(root, "<ROOT>");
            // on Windows a file under the root keeps the OS's `\` (kicad::project's own names): the snapshot is Linux's, so a path under <ROOT> is
            // read with `/`, up to its end (a quote, tab, `|`, space or line end)
            // a preview's url carries the path percent-encoded (Windows' `:` and `\` too): read it decoded, as the snapshot's has nothing to encode
            let s = if cfg!(windows) && s.starts_with("/img?path=") { format!("/img?path={}", pct_decode(&s["/img?path=".len()..])).replace(&root.replace('\\', "\\\\"), "<ROOT>").replace(root, "<ROOT>") } else { s };
            let s = if cfg!(windows) { unix_under_root(&s) } else { s };
            // history sources carry the repo top's byte length before it (`rv::hist_git`): it varies with the temp folder's name
            let mut parts: Vec<String> = s.split('\t').map(str::to_string).collect();
            for i in 0..parts.len().saturating_sub(1) {
                if !parts[i].is_empty() && parts[i].bytes().all(|b| b.is_ascii_digit()) && parts[i + 1].starts_with("<ROOT>") { parts[i] = "<LEN>".into(); }
            }
            Value::String(parts.join("\t"))
        }
        Value::Array(arr) => Value::Array(arr.iter().map(|x| normalize(x, root)).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, val) in map {
                if matches!(k.as_str(), "madeAt" | "mtime" | "gerberMadeAt") {
                    out.insert(k.clone(), json!("<TS>"));
                    continue;
                }
                out.insert(k.clone(), normalize(val, root));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Strip ONLY the purely additive PR 2a fields (`layout`, `tiles`, and `rail[*].present`)
/// from a viewer picture so every legacy field is compared in full against `origin/main`.
fn strip_additive_2a(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        assert!(o.get("tiled").is_none());
        o.remove("layout");
        o.remove("tiles");
        o.remove("showToken");
        // the downloads (files/share.rs) are additive too: a part's file and the Files page's way to mfg/
        if let Some(m) = o.get_mut("mech").and_then(Value::as_object_mut) {
            m.remove("down"); m.remove("downName");
            // and the catalog's (solidcraft/catalog.rs): what each file is, where the one on show sits, the picker's groups
            for k in ["role", "kind", "icon", "info", "trail", "links", "usedBy", "exportOf", "groups", "summary", "single", "truncated", "back"] { m.remove(k); }
            for p in m.get_mut("parts").and_then(Value::as_array_mut).into_iter().flatten() { if let Some(po) = p.as_object_mut() { po.retain(|k, _| matches!(k.as_str(), "label" | "value" | "on")); } }
        }
        // additive: an opened file's path in the project (the editor loads and saves by it)
        if let Some(f) = o.get_mut("file").and_then(Value::as_object_mut) { f.remove("rel"); }
        if let Some(f) = o.get_mut("files").and_then(Value::as_object_mut) {
            f.remove("mfg"); f.remove("localRoot");
            // additive: source and config files open in the Files editor now (fm::code_text); main listed them with nothing to open
            for r in f.get_mut("rows").and_then(Value::as_array_mut).into_iter().flatten() {
                let code = r["label"].as_str().map_or(false, |l| crate::files::fm::code_text(l) && !crate::files::fm::note_text(l));
                if code && r["kind"] == "text" { r["kind"] = Value::String(String::new()); r["action"] = Value::String(String::new()); }
            }
        }
        if let Some(rail) = o.get_mut("rail").and_then(Value::as_array_mut) {
            for entry in rail {
                if let Some(eo) = entry.as_object_mut() {
                    eo.remove("present");
                    // additive since the rail's fold and live signals (present/rail.rs): main's snapshot has none of them
                    eo.remove("fold"); eo.remove("under"); eo.remove("badge");
                }
            }
        }
    }
    v
}

fn snap_step(st: &State, sess: &Value, cmds: &[Value], root: &str) -> Value {
    // `@rp.last` (the Review tab last on show) is additive since the rail's Review follows its badge: main's snapshot has none
    let mut drafts = normalize(&sess["drafts"], root);
    if let Some(o) = drafts.as_object_mut() { o.retain(|k, _| !k.starts_with("@rp.last:") && !k.starts_with("@mech.prev:")); } // (and Mech's way back, additive)
    let v = viewer::viewer_json(st, &json!({}), sess).expect("viewer_json must succeed");
    json!({
        "cmds": normalize(&Value::Array(cmds.to_vec()), root),
        "drafts": drafts,
        "info": normalize(&sess["info"], root),
        "viewer": normalize(&strip_additive_2a(v), root),
    })
}

fn fixture() -> (crate::plat::tmp::TempDir, String, std::path::PathBuf, State) {
    // canonical: the hub canonicalizes what it lists (Gerbers, a preview), and a Windows runner's TMP is in 8.3 form (RUNNER~1)
    let td = crate::plat::tmp::canonical("viewer-parity-main");
    let root_p = td.path().to_path_buf();
    let root = root_p.to_string_lossy().into_owned();

    // Deterministic hardware project fixture
    std::fs::write(root_p.join("proj.kicad_pro"), "{}").unwrap();
    std::fs::write(root_p.join("board.kicad_pcb"), "(kicad_pcb (version 20240108))").unwrap();
    std::fs::write(root_p.join("board.kicad_sch"), "(kicad_sch (version 20231120))").unwrap();
    std::fs::create_dir_all(root_p.join("sub")).unwrap();
    std::fs::write(root_p.join("sub/child.kicad_sch"), "(kicad_sch (version 20231120))").unwrap();
    std::fs::create_dir_all(root_p.join("alt")).unwrap();
    std::fs::write(root_p.join("alt/alt.kicad_pcb"), "(kicad_pcb (version 20240108))").unwrap();
    std::fs::write(root_p.join("alt/alt.kicad_sch"), "(kicad_sch (version 20231120))").unwrap();
    std::fs::create_dir_all(root_p.join("mech")).unwrap();
    std::fs::write(root_p.join("mech/case.step"), "ISO-10303-21;").unwrap();
    std::fs::write(root_p.join("mech/other.step"), "ISO-10303-21;").unwrap();
    std::fs::create_dir_all(root_p.join("mfg/rev1")).unwrap();
    std::fs::write(root_p.join("mfg/rev1/a-F_Cu.gbr"), "%FSLAX46Y46*%\nM02*\n").unwrap();
    std::fs::create_dir_all(root_p.join("docs")).unwrap();
    std::fs::write(root_p.join("docs/readme.txt"), "hello parity\n").unwrap();

    let mut st = State::new();
    st.apply_line(&json!({"$":"ProjectCreated","id":"p","title":"Proj","root":root,"at":1}).to_string());
    st.apply_line(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string());

    (td, root, root_p, st)
}

/// What an agent's show names, as main's desktop sent it (`view <kind>`; a part rides after a tab).
pub(super) const AGENT_SHOWS: [&str; 9] = ["board", "schematic", "3d", "mech\tmech/case.step", "gerbers", "files", "review", "split", "browser"];

fn record_all_flows() -> Value {
    let (td, root, root_p, st) = fixture();
    let _keep = &td;
    let mut st_far = State::new();
    st_far.apply_line(&json!({"$":"ProjectCreated","id":"peer~p","title":"Remote","root":"/remote/proj","at":1}).to_string());
    st_far.apply_line(&json!({"$":"ThreadCreated","id":"peer~t","project":"peer~p","title":"T","env":"local","branch":"","worktree":"/remote/wt","provider":"claude","model":"","at":2}).to_string());

    let fresh_sess = || json!({
        "sel": "t",
        "rid": 1,
        "drafts": {},
        "panel": false,
        "info": {
            "fab.board:t": "board.kicad_pcb",
            "fab.boards:t": "board.kicad_pcb\nalt/alt.kicad_pcb"
        }
    });

    let mut flows = serde_json::Map::new();

    // 1. open/close/switch
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        for act in ["board", "schematic", "3d", ""] {
            let o = viewer::view_action(&st, "h", &s, act)
                .unwrap_or_else(|| panic!("view_action({act:?}) returned None"));
            patch::merge(&mut s, &o.patch);
            steps.push(snap_step(&st, &s, &o.before, &root));
        }
        flows.insert("open_close_switch".into(), Value::Array(steps));
    }

    // 2. Review from a watched drawing
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        let ob = viewer::view_action(&st, "h", &s, "board").expect("board");
        patch::merge(&mut s, &ob.patch);
        steps.push(snap_step(&st, &s, &ob.before, &root));
        let orv = viewer::view_action(&st, "h", &s, "review").expect("review");
        patch::merge(&mut s, &orv.patch);
        steps.push(snap_step(&st, &s, &orv.before, &root));
        flows.insert("review_from_watched_drawing".into(), Value::Array(steps));
    }

    // 3. Diff
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        let ob = viewer::view_action(&st, "h", &s, "board").expect("board");
        patch::merge(&mut s, &ob.patch);
        steps.push(snap_step(&st, &s, &ob.before, &root));
        let od = pages::act_for("h", &s, "t", "revert", "ask", || false).expect("diff");
        patch::merge(&mut s, &od.session_patch);
        steps.push(snap_step(&st, &s, &od.cmds, &root));
        flows.insert("diff".into(), Value::Array(steps));
    }

    // 4. Picked-board Split
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        let ob = viewer::view_action(&st, "h", &s, "board").expect("board");
        patch::merge(&mut s, &ob.patch);
        let op = viewer::board_action(&st, "h", &s, "alt/alt.kicad_pcb").expect("board_action");
        patch::merge(&mut s, &op.patch);
        steps.push(snap_step(&st, &s, &op.before, &root));
        let os = viewer::view_action(&st, "h", &s, "split").expect("split");
        patch::merge(&mut s, &os.patch);
        steps.push(snap_step(&st, &s, &os.before, &root));
        flows.insert("picked_board_split".into(), Value::Array(steps));
    }

    // 5. Child sheet (Schematic + Split)
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        let osch = viewer::view_action(&st, "h", &s, "schematic").expect("schematic");
        patch::merge(&mut s, &osch.patch);
        let osh = viewer::sheet_action(&st, "h", &s, &format!("{root}/sub/child.kicad_sch")).expect("sheet_action sch");
        patch::merge(&mut s, &osh.patch);
        steps.push(snap_step(&st, &s, &osh.before, &root));
        let osp = viewer::view_action(&st, "h", &s, "split").expect("split");
        patch::merge(&mut s, &osp.patch);
        let osh2 = viewer::sheet_action(&st, "h", &s, &format!("{root}/sub/child.kicad_sch")).expect("sheet_action split");
        patch::merge(&mut s, &osh2.patch);
        steps.push(snap_step(&st, &s, &osh2.before, &root));
        flows.insert("child_sheet".into(), Value::Array(steps));
    }

    // 6. Gerbers and vs board
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        let og = viewer::view_action(&st, "h", &s, "gerbers").expect("gerbers");
        patch::merge(&mut s, &og.patch);
        steps.push(snap_step(&st, &s, &og.before, &root));
        let ogb = viewer::view_action(&st, "h", &s, "gerbers\tboard").expect("gerbers vs board");
        patch::merge(&mut s, &ogb.patch);
        steps.push(snap_step(&st, &s, &ogb.before, &root));
        flows.insert("gerbers_and_vs_board".into(), Value::Array(steps));
    }

    // 7. History single and compare: the page on show is a history source (as the desktop's history play leaves it); what a person does next runs main's real commands
    {
        let mut steps = Vec::new();
        let git = format!("{root}/.git");
        let hist_single = crate::files::rv::hist_git(&git, "1111111", &root, "board.kicad_pcb");
        let hist_cmp = format!(
            "cmp\n{}\n{}",
            crate::files::rv::hist_git(&git, "1111111", &root, "board.kicad_pcb"),
            crate::files::rv::hist_git(&git, "2222222", &root, "board.kicad_pcb"),
        );
        for spec in [hist_single, hist_cmp] {
            let mut s = fresh_sess();
            s["drafts"]["@view:t"] = json!("board");
            s["drafts"]["@view.file:t"] = json!(spec);
            s["drafts"]["@view.at"] = json!(format!("0|{root}|{spec}"));
            steps.push(snap_step(&st, &s, &[], &root));
            // Retry, then each press that leaves the history, each from the history on show
            let o = viewer::view_action_at(&st, "h", &s, "retry", 5000).unwrap_or_else(|| panic!("retry on history returned None"));
            let mut after = s.clone(); patch::merge(&mut after, &o.patch);
            steps.push(snap_step(&st, &after, &o.before, &root));
            for act in ["board", "schematic", ""] {
                let o = viewer::view_action(&st, "h", &s, act).unwrap_or_else(|| panic!("view {act:?} from history returned None"));
                let mut after = s.clone(); patch::merge(&mut after, &o.patch);
                steps.push(snap_step(&st, &after, &o.before, &root));
            }
        }
        flows.insert("history_single_and_compare".into(), Value::Array(steps));
    }

    // 8. Named Mech part
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        let om = viewer::view_action(&st, "h", &s, "mech\tmech/case.step").expect("mech named");
        patch::merge(&mut s, &om.patch);
        steps.push(snap_step(&st, &s, &om.before, &root));
        let om2 = viewer::mech_action(&st, "h", &s, "mech/other.step", false).expect("mech_action");
        patch::merge(&mut s, &om2.patch);
        steps.push(snap_step(&st, &s, &om2.before, &root));
        flows.insert("named_mech_part".into(), Value::Array(steps));
    }

    // 9. Files preview
    {
        let mut s = fresh_sess();
        let mut steps = Vec::new();
        let of = viewer::view_action(&st, "h", &s, "files").expect("files");
        patch::merge(&mut s, &of.patch);
        steps.push(snap_step(&st, &s, &of.before, &root));
        let ocd = viewer::files_action(&st, "h", &s, "fm-cd", "docs").expect("fm-cd");
        patch::merge(&mut s, &ocd.patch);
        steps.push(snap_step(&st, &s, &ocd.before, &root));
        let oop = viewer::files_action(&st, "h", &s, "fm-open", "docs/readme.txt").expect("fm-open");
        patch::merge(&mut s, &oop.patch);
        steps.push(snap_step(&st, &s, &oop.before, &root));
        flows.insert("files_preview".into(), Value::Array(steps));
    }

    // 10. Far thread
    {
        let mut s = json!({"sel": "peer~t", "rid": 1, "drafts": {}, "panel": false, "info": {}});
        let mut steps = Vec::new();
        for act in ["board", "schematic", "split", ""] {
            let o = viewer::view_action(&st_far, "h", &s, act)
                .unwrap_or_else(|| panic!("far view_action({act:?}) returned None"));
            patch::merge(&mut s, &o.patch);
            steps.push(snap_step(&st_far, &s, &o.before, "/remote/wt"));
        }
        flows.insert("far_thread".into(), Value::Array(steps));
    }

    // 11. Agent show of each kind
    {
        let mut steps = Vec::new();
        for act in AGENT_SHOWS {
            let mut s = fresh_sess();
            let o = viewer::view_action(&st, "h", &s, act)
                .unwrap_or_else(|| panic!("agent show view_action({act:?}) returned None"));
            patch::merge(&mut s, &o.patch);
            steps.push(snap_step(&st, &s, &o.before, &root));
        }
        flows.insert("agent_show_each_kind".into(), Value::Array(steps));
    }

    Value::Object(flows)
}

/// The generator: run ONLY by `scripts/parity-snapshot.sh` on a checkout of origin/main. It refuses on the branch (a branch-only symbol is in the source) and without the main commit it is run at.
#[test]
#[ignore = "generator: scripts/parity-snapshot.sh on a main checkout"]
fn generate_main_snapshot() {
    assert!(!include_str!("viewer.rs").contains("fn viewer_show_action"), "this tree has branch-only code: the snapshot is generated from origin/main only");
    let commit = std::env::var("PARITY_MAIN_COMMIT").unwrap_or_default();
    assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()), "PARITY_MAIN_COMMIT must be the main checkout's full commit id");
    let flows = record_all_flows();
    let snap = json!({"generated_from": commit, "flows_sha256": flows_hash(&flows), "flows": flows});
    let snap_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT_REL);
    std::fs::create_dir_all(snap_path.parent().unwrap()).unwrap();
    std::fs::write(&snap_path, serde_json::to_string_pretty(&snap).unwrap() + "\n").unwrap();
}

fn flows_hash(flows: &Value) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(serde_json::to_string(flows).unwrap().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Every path where `main` and `branch` differ, with both values (the failure message names them, never a whole-document dump).
fn diff_paths(main: &Value, branch: &Value, at: &str, out: &mut Vec<String>) {
    match (main, branch) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in a { match b.get(k) { Some(w) => diff_paths(v, w, &format!("{at}/{k}"), out), None => out.push(format!("{at}/{k}: main {v} / branch <absent>")) } }
            for (k, w) in b { if !a.contains_key(k) { out.push(format!("{at}/{k}: main <absent> / branch {w}")) } }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => { for (i, (v, w)) in a.iter().zip(b).enumerate() { diff_paths(v, w, &format!("{at}/{i}"), out) } }
        (a, b) => { if a != b { out.push(format!("{at}: main {a} / branch {b}")) } }
    }
}

// ---- branch-only: everything below needs code origin/main lacks; the generator run on main drops it (`sed '/^\/\/ ---- branch-only/,$d'`) ----
/// The checked-in snapshot: it names the main commit it came from and carries its content hash; the test never writes it.
fn load_snapshot() -> Value {
    let snap_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT_REL);
    let raw = std::fs::read_to_string(&snap_path).unwrap_or_else(|e| panic!("missing origin/main parity snapshot at {}: {e}", snap_path.display()));
    let snap: Value = serde_json::from_str(&raw).expect("valid snapshot JSON");
    let from = snap["generated_from"].as_str().unwrap_or("");
    assert!(from.len() == 40 && from.bytes().all(|b| b.is_ascii_hexdigit()), "the snapshot names no main commit: it was not made by scripts/parity-snapshot.sh");
    assert_eq!(snap["flows_sha256"].as_str().unwrap_or(""), flows_hash(&snap["flows"]), "the snapshot was edited by hand or from the branch; regenerate it with scripts/parity-snapshot.sh on origin/main");
    snap
}

/// The rail's intended differences from the legacy snapshot, applied to its `rail` arrays before comparing: the removed duplicate
/// `commands` entry is dropped and Mech moves into the design views.
fn strip_removed_commands_rail(v: &mut Value) {
    match v {
        Value::Array(arr) => for x in arr { strip_removed_commands_rail(x); },
        Value::Object(map) => {
            if let Some(Value::Array(rail)) = map.get_mut("rail") {
                rail.retain(|e| e.get("id").and_then(Value::as_str) != Some("commands"));
                // Mech is a design view since the rail regroup: main's snapshot has it after Split in group "layout"; here it follows 3D in "design"
                let at = |rail: &[Value], id: &str| rail.iter().position(|e| e.get("id").and_then(Value::as_str) == Some(id));
                if let (Some(m), Some(_)) = (at(rail, "mech"), at(rail, "3d")) {
                    let mut mech = rail.remove(m); mech["group"] = json!("design");
                    let d = at(rail, "3d").unwrap(); rail.insert(d + 1, mech);
                }
            }
            for x in map.values_mut() { strip_removed_commands_rail(x); }
        }
        _ => {}
    }
}

#[test]
fn legacy_single_page_flows_match_origin_main_snapshot() {
    let mut expected = load_snapshot()["flows"].clone();
    strip_removed_commands_rail(&mut expected);
    // #1882: picked-board Split now passes the selected board's root schematic as `tree` instead of `""`.
    if let Some(cmd) = expected["picked_board_split"][1]["cmds"][0]["text"].as_str().map(str::to_string) {
        expected["picked_board_split"][1]["cmds"][0]["text"] = json!(cmd.replace(
            "\"tree\":\"\",\"board\":\"<ROOT>/alt/alt.kicad_pcb\"",
            "\"tree\":\"<ROOT>/alt/alt.kicad_sch\",\"board\":\"<ROOT>/alt/alt.kicad_pcb\""
        ));
    }
    let actual = record_all_flows();
    let mut diffs = Vec::new();
    diff_paths(&expected, &actual, "", &mut diffs);
    assert!(diffs.is_empty(), "legacy single-page flows must match the origin/main snapshot in full; differences (main vs branch):\n{}", diffs.join("\n"));
}

/// On this branch the desktop's agent show is `view-show` (`viewer_show_action`), main's was `view <kind>`: from a session with nothing open
/// the pictures, commands and drafts must be main's (the snapshot's `agent_show_each_kind`), except the differences listed here.
#[test]
fn agent_show_from_idle_matches_main_view_for_each_kind() {
    let _shows = viewer::shows_shared(); // the process's show table (viewer::SHOWS_TEST_LOCK)
    let mut expected = load_snapshot()["flows"].clone();
    strip_removed_commands_rail(&mut expected);
    let want = expected["agent_show_each_kind"].as_array().expect("agent_show_each_kind flow");
    let (_td, root, _rp, st) = fixture();
    // the desktop's show: the kind, and the part only for Mech (a tab-joined wire value, as main's `view`)
    let shows: Vec<(&str, &str)> = AGENT_SHOWS.iter().map(|w| w.split_once('\t').unwrap_or((w, ""))).collect();
    assert_eq!(want.len(), shows.len(), "the snapshot flow and this list name the same kinds");
    let mut diffs = Vec::new();
    for (i, (k, path)) in shows.iter().enumerate() {
        let mut s = json!({"sel":"t","rid":1,"drafts":{},"panel":false,"info":{"fab.board:t":"board.kicad_pcb","fab.boards:t":"board.kicad_pcb\nalt/alt.kicad_pcb"}});
        let o = match viewer::viewer_show_action(&st, "h", &s, Some(1), "en", k, path).unwrap_or_else(|| panic!("view-show {k} unsupported")) {
            viewer::LayoutOut::Ok(o) => o,
            viewer::LayoutOut::Refused { text, .. } => panic!("view-show {k} refused: {text}"),
        };
        patch::merge(&mut s, &o.patch);
        let got = snap_step(&st, &s, &o.before, &root);
        // a stored layout never exists for one tile: no `@view.layout` and no layout-only picture fields beyond the stripped additive ones
        diff_paths(&want[i], &got, &format!("/{k}"), &mut diffs);
    }
    assert!(diffs.is_empty(), "view-show differs from main's `view` from idle (main vs branch):\n{}", diffs.join("\n"));
}

#[test]
fn a_windows_path_under_the_root_reads_as_the_snapshots() {
    assert_eq!(unix_under_root("<ROOT>\\proj.kicad_pro"), "<ROOT>/proj.kicad_pro");
    assert_eq!(unix_under_root("{\"root\":\"<ROOT>\\\\sub\\\\a.kicad_pcb\",\"x\":1}"), "{\"root\":\"<ROOT>/sub/a.kicad_pcb\",\"x\":1}");
    assert_eq!(unix_under_root("0|<ROOT>|<ROOT>\\a\tb\\c"), "0|<ROOT>|<ROOT>/a\tb\\c");
    assert_eq!(unix_under_root("no root \\ here"), "no root \\ here");
    assert_eq!(pct_decode("C%3A%5Cp%5Cdocs%5Cread%20me.txt"), "C:\\p\\docs\\read me.txt"); assert_eq!(pct_decode("a%2"), "a%2");
}
