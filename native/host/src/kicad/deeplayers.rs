//! Boards with more than 32 copper layers, which is KiCad's limit. Backplane-eCAD up to 10.99.0-bp.18.7 knows the layers to In30.Cu: what lies
//! deeper it leaves out of design rule checks, zone fills and exports, and says that all went well (a board with a short passes). Backplane does
//! not send it such a board's checks, fills, exports and edits, and says why; a server or package that lists `CAP` is sent them. Regular KiCad
//! is left alone: it opens such a board, though its checks are not right there either.
//! From 10.99.0-bp.18.8 on it does not open such a board at all (`start_refused`), also not to read it.
//! The board is asked as it is on disk; raising an open one past the limit is refused too, so the file says what the server has.
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const CAP: &str = "board-copper-layers-64";
const MOST: usize = 32;

/// What is said instead of a result.
fn why(n: usize) -> String {
    format!("This board has {n} copper layers. KiCad supports at most {MOST}, and Backplane-eCAD would leave the deeper ones out of checks, zone fills and exports without saying so. This step was not run. Regular KiCad opens such a board, but its checks are not reliable there either.")
}

/// The copper layers a board file's text lists in its `(layers ...)`; None when the list is not (whole) in `b`.
fn listed(b: &[u8]) -> Option<usize> {
    let (mut depth, mut i, mut n, mut inside) = (0usize, 0usize, 0usize, false);
    let mut words = 0; // of the layer being read
    while i < b.len() {
        match b[i] {
            b'(' => {
                depth += 1;
                words = 0;
                if depth == 2 && !inside {
                    let at = i + 1 + b[i + 1..].iter().position(|c| !c.is_ascii_whitespace())?;
                    let rest = b.get(at..at + 7)?;
                    inside = rest.starts_with(b"layers") && (rest[6].is_ascii_whitespace() || rest[6] == b'(');
                }
                i += 1;
            }
            b')' => {
                if inside && depth == 2 { return Some(n) }
                depth = depth.checked_sub(1)?;
                i += 1;
            }
            c if c.is_ascii_whitespace() => i += 1,
            c => {
                let quoted = c == b'"';
                let from = if quoted { i + 1 } else { i };
                let mut to = from;
                if quoted {
                    while *b.get(to)? != b'"' { to += if b[to] == b'\\' { 2 } else { 1 } }
                    i = to + 1;
                } else {
                    while !matches!(b.get(to)?, b'(' | b')' | b'"') && !b[to].is_ascii_whitespace() { to += 1 }
                    i = to;
                }
                // (0 "F.Cu" signal): the number, then KiCad's own name
                words += 1;
                if inside && depth == 3 && words == 2 && b[from..to].ends_with(b".Cu") { n += 1 }
            }
        }
    }
    None
}

/// The copper layers of the board at `path`; None when it cannot be read or lists none (KiCad then says what is wrong with it).
fn copper_layers(path: &Path) -> Option<usize> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut b = vec![];
    // (the list comes before the board's items)
    (&mut f).take(256 << 10).read_to_end(&mut b).ok()?;
    if let Some(n) = listed(&b) { return Some(n) }
    f.read_to_end(&mut b).ok()?;
    listed(&b)
}

/// Whether `cli` is a Backplane-eCAD that leaves layers out. Its command-line program cannot be asked, so its package is.
pub fn limited(cli: &str) -> bool {
    if !super::blood::is_cli(cli) { return false }
    let root = Path::new(cli).parent().and_then(Path::parent).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
    !super::ipc::manifest_of(&root)["capabilities"].as_array().is_some_and(|a| a.iter().any(|c| c == CAP))
}

/// Why `cli` is not run on the board at `path`; None when it can be.
pub fn board_refused(cli: &str, path: &Path) -> Option<String> {
    if !limited(cli) { return None }
    copper_layers(path).filter(|n| *n > MOST).map(why)
}

/// The same for a command line: any command on a `.kicad_pcb`.
pub fn args_refused<S: AsRef<Path>>(cli: &str, args: &[S]) -> Option<String> {
    args.iter().map(|a| a.as_ref()).filter(|p| is_board(&p.to_string_lossy())).find_map(|p| board_refused(cli, p))
}

/// What the agents' own `kicad-cli` (agents/kicadsel.rs) runs first, where `limited`: the same refusal, as a few lines of sh. A board with more
/// than 32 copper layers has a layer In31.Cu, `(64 "In31.Cu" signal)`, however it is laid out over lines; in a text its quotes have a backslash.
pub fn sh_check() -> String {
    format!("if [ \"$2\" != import ]; then for f in \"$@\"; do case \"$f\" in *.[kK][iI][cC][aA][dD]_[pP][cC][bB]) if {{ LC_ALL=C tr '\\t\\r\\n' '   ' < \"$f\" | LC_ALL=C grep -aEq '\\( *[0-9]+ +(\"In31\\.Cu\"|In31\\.Cu +[a-z])'; }} 2>/dev/null; then echo '{SHELL_WHY}' >&2; exit 2; fi;; esac; done; fi\n")
}
/// The same for cmd, around the line that runs the program. (A loop over `%*` would trip over a bracket in a path. findstr reads line by line,
/// so the number, the name, or both may begin a line; `.` is the quote. It opens no path written with /, so it gets the full one.)
pub fn cmd_checked(run: &str) -> String {
    let find: String = ["([ \t]*[0-9][0-9]*[ \t][ \t]*.In31\\.Cu.", "([ \t]*[0-9][0-9]*[ \t][ \t]*In31\\.Cu[ \t]", "^[ \t]*[0-9][0-9]*[ \t][ \t]*.In31\\.Cu.", "^[ \t]*.In31\\.Cu."].iter().map(|t| format!(" /C:\"{t}\"")).collect();
    format!("if /I \"%~2\"==\"import\" goto run\r\n:next\r\nif \"%~1%~2%~3\"==\"\" goto run\r\nif /I \"%~x1\"==\".kicad_pcb\" findstr /R{find} \"%~f1\" >nul 2>nul && goto deep\r\nshift\r\ngoto next\r\n:run\r\n{run}exit /b %errorlevel%\r\n:deep\r\necho {SHELL_WHY} 1>&2\r\nexit /b 2\r\n")
}
// (no quotes, brackets or signs that sh or cmd would read)
const SHELL_WHY: &str = "Backplane: this board has more than 32 copper layers, which is the most KiCad supports, and Backplane-eCAD would leave the deeper ones out without saying so. Nothing was run. Regular KiCad opens such a board, but its checks are not reliable there either.";

/// The commands that go on for such a board: what reads it, opens and closes it, shows or selects in it, and what is not about a board at all
/// (libraries, simulations). Everything else would check, fill, export or change it, and so would a command that is new here.
fn goes_on(short: &str, msg: &Value) -> bool {
    // (what is connected goes by the layers it knows)
    if short == "GetConnectedItems" { return false }
    if short == "EndCommit" { return msg["action"] == "CMA_DROP" || msg["action"] == 2 }
    ["Get", "List", "Describe", "Search", "Inspect", "Expand", "Stop", "Cancel", "Show"].iter().any(|p| short.starts_with(p))
        || matches!(short, "Ping" | "HitTest" | "CheckPadstackPresenceOnLayers" | "SaveDocumentToString" | "SaveSelectionToString" | "CreateDocument" | "OpenDocument" | "CloseDocument" | "CloseAllDocuments" | "RevertDocument" | "Shutdown"
            | "AddToSelection" | "RemoveFromSelection" | "ClearSelection" | "SelectItems" | "CommentSelection" | "FocusOnItems" | "SetActiveLayer" | "SetVisibleLayers" | "SetAgentActivity" | "SetHostMarkers" | "SetHostGeometry" | "SetTheme" | "HideFrame" | "AttachToParent"
            | "AddLibraryTableEntry" | "UpdateLibraryTableEntry" | "DeleteLibraryTableEntry" | "ReloadLibrary" | "LoadAllLibraries" | "ImportLibraryItems" | "SaveLibraryItems" | "DeleteLibraryItems" | "RunSimulation" | "SetSimulationSetup" | "AssignSimulationModel")
}

/// Why command `ty` is not sent for the document at `path` ("" when that is not known) of project `pro`, to a server with `caps`; None when it
/// can be. `ours`: it is a Backplane-eCAD.
pub fn ipc_refused(ours: bool, caps: &[String], pro: &str, path: &str, ty: &str, msg: &Value) -> Option<String> {
    if !ours || caps.iter().any(|c| c == CAP) { return None }
    let short = ty.rsplit('.').next().unwrap_or(ty);
    let asked = match (short, &msg["copper_layer_count"]) {
        ("SetBoardEnabledLayers", Value::Null) => 0,
        // ("34" and the like would be sent as the number)
        ("SetBoardEnabledLayers", n) => match n.as_u64() { Some(n) => n as usize, None => return Some("copper_layer_count is a whole number. The layers were not changed.".into()) },
        ("UpdateBoardStackup", _) => msg["stackup"]["layers"].as_array().map_or(0, |a| a.iter().filter(|l| l["layer"].as_str().is_some_and(|n| n.ends_with("_Cu"))).count()),
        _ => 0,
    };
    if asked > MOST { return Some(why(asked).replacen("This board has", "This would give the board", 1)) }
    if goes_on(short, msg) { return None }
    copper_layers(&board_of(pro, path, ty, msg)?).filter(|n| *n > MOST).map(why)
}

/// The first version whose server does not open such a board: it ends as it starts. Earlier ones read it.
const SHUT: &str = "10.99.0-bp.18.8";

/// Why a Backplane-eCAD server with `caps` is not started for project `pro`: it would open the project's board, and cannot. `version` is the
/// package's own (the program says its engine's). A board of another name is not opened at the start, and the server says itself what is wrong.
pub fn start_refused(caps: &[String], version: impl FnOnce() -> String, pro: &str) -> Option<String> {
    if caps.iter().any(|c| c == CAP) { return None }
    let n = copper_layers(&Path::new(pro).with_extension("kicad_pcb")).filter(|n| *n > MOST)?;
    if !super::kserve::version_ge(&version(), SHUT) { return None }
    Some(format!("This project's board has {n} copper layers. KiCad supports at most {MOST}, and Backplane-eCAD does not open a deeper board, so here it cannot be read either, nor can anything else in its project. This step was not run. Regular KiCad opens such a board, but its checks are not reliable there either."))
}

/// Whether `path` names a board file.
pub fn is_board(path: &str) -> bool { Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("kicad_pcb")) }

/// The board file a command is about: the one it names, else the one asked for, else the project's. None for a schematic.
fn board_of(pro: &str, path: &str, ty: &str, msg: &Value) -> Option<PathBuf> {
    let short = ty.rsplit('.').next().unwrap_or(ty);
    let job = if msg["job"].is_object() { &msg["job"] } else { msg };
    let doc = [&msg["board"], &msg["document"], &job["job_settings"]["document"], &msg["header"]["document"]].into_iter().find(|d| d.is_object());
    // (the one command that is sent for the schematic and changes the board)
    if short != "UpdateBoardFromSchematic" {
        if let Some(d) = doc {
            if d["type"] == "DOCTYPE_SCHEMATIC" || d["type"] == 1 || d["sheet_path"].is_object() { return None }
            if let Some(f) = d["board_filename"].as_str().filter(|f| !f.is_empty()) { return Some(Path::new(pro).parent()?.join(f)) }
        }
        if msg["kind"] == "FK_SCH" || msg["kind"] == 2 || ty.contains(".schematic.") { return None }
        if matches!(short, "AnnotateSchematic" | "UpdateSymbolsFromLibrary" | "SyncSheetPins" | "SetSchematicErcRules") { return None }
        if is_board(path) { return Some(path.into()) }
        let board = ty.contains(".board.") || !msg["kind"].is_null() || msg["board"].is_object();
        if !board && !path.to_ascii_lowercase().ends_with(".kicad_pro") { return None }
    }
    let same = Path::new(pro).with_extension("kicad_pcb");
    if same.is_file() { return Some(same) }
    // (a project's board can have another name)
    Some(super::project::read(&Path::new(pro).parent()?.to_string_lossy()).pcb).filter(|p| !p.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plat::tmp::{self, TempDir};
    use serde_json::json;

    fn board(n: usize) -> String {
        let inner: String = (1..n - 1).map(|i| format!("\t\t({} \"In{i}.Cu\" signal \"Plane (\\\"{i}\\\")\")\n", 2 * i + 2)).collect();
        format!("(kicad_pcb\n\t(version 20241229)\n\t(general (thickness 1.6))\n\t(title_block (title \"a (layers (0 \\\"x.Cu\\\"\"))\n\t(layers\n\t\t(0 \"F.Cu\" signal)\n{inner}\t\t(2 \"B.Cu\" power)\n\t\t(25 \"Edge.Cuts\" user \"My.Cu\")\n\t)\n\t(footprint \"L:R\" (layer \"F.Cu\") (pad \"1\" thru_hole circle (layers \"*.Cu\" \"*.Mask\")))\n)\n")
    }
    /// A package folder with the program `name`, and a 32-, 34- and 48-layer board beside it.
    fn package(name: &str, caps: &[&str]) -> (TempDir, String) {
        let d = tmp::dir("deep");
        std::fs::create_dir_all(d.path().join("bin")).unwrap();
        std::fs::write(d.path().join("manifest.json"), json!({"version": "10.99.0-bp.18.7", "capabilities": caps}).to_string()).unwrap();
        for n in [32, 34, 48] { std::fs::write(d.path().join(format!("b{n}.kicad_pcb")), board(n)).unwrap() }
        let cli = d.path().join("bin").join(name).to_string_lossy().into_owned();
        (d, cli)
    }

    #[test]
    fn copper_layers_are_counted_in_the_list_alone() {
        for n in [2, 4, 32, 34, 64] { assert_eq!(listed(board(n).as_bytes()), Some(n)) }
        assert_eq!(listed(b"(kicad_pcb (version 4) (layers (0 F.Cu signal) (31 B.Cu signal) (44 Edge.Cuts user)) (net 0 \"\"))"), Some(2));
        for (from, to) in [("\t(layers\n", "\n( layers\n"), ("\t(layers\n", "(\n\tlayers"), ("(layers\n\t\t(0", "(layers(0"), ("(66 \"In32.Cu\"", "( 66\n\"In32.Cu\"")] {
            let b = board(34); assert!(b.contains(from), "{from}"); assert_eq!(listed(b.replacen(from, to, 1).as_bytes()), Some(34), "{to:?}");
        }
        let b = board(34);
        for cut in [0, 1, 40, b.find("In20").unwrap(), b.find("(footprint").unwrap() - 4] { assert_eq!(listed(&b.as_bytes()[..cut]), None, "{cut}") }
        for odd in [&b"(kicad_sch (version 1))"[..], b"))", b"(a \"\\", b"(kicad_pcb (pad (layers \"F.Cu\")))"] { assert_eq!(listed(odd), None) }
    }

    #[test]
    fn a_list_behind_a_long_header_is_found() {
        let d = tmp::dir("deep"); let p = d.path().join("b.kicad_pcb");
        std::fs::write(&p, board(34).replace("(title \"", &format!("(comment 1 \"{}\") (title \"", "x".repeat(300 << 10)))).unwrap();
        assert_eq!(copper_layers(&p), Some(34));
        assert_eq!(copper_layers(&d.path().join("none.kicad_pcb")), None);
    }

    #[test]
    fn our_program_is_not_run_on_a_board_deeper_than_it_knows() {
        let at = |d: &TempDir, n: usize| d.path().join(format!("b{n}.kicad_pcb")).to_string_lossy().into_owned();
        for name in ["blood-kicad-cli", "blood-kicad-cli.exe"] {
            let (d, cli) = package(name, &["gerber"]);
            for cmd in [&["pcb", "drc", "--refill-zones"][..], &["pcb", "export", "step", "-o", "x.step"], &["pcb", "render"]] {
                let args = |n: usize| cmd.iter().map(|s| s.to_string()).chain([at(&d, n)]).collect::<Vec<_>>();
                assert_eq!(args_refused(&cli, &args(32)), None);
                for n in [34, 48] {
                    let why = args_refused(&cli, &args(n)).unwrap();
                    assert!(why.contains(&format!("{n} copper layers")) && why.contains("at most 32") && why.contains("Regular KiCad"), "{why}");
                }
            }
            assert_eq!(args_refused(&cli, &["sch", "erc", "a.kicad_sch"]), None);
        }
        let (d, cli) = package("blood-kicad-cli", &[CAP]);
        assert_eq!(args_refused(&cli, &["pcb".to_string(), "drc".into(), at(&d, 48)]), None);
        let (d, cli) = package("kicad-cli", &[]);
        assert_eq!(args_refused(&cli, &["pcb".to_string(), "drc".into(), at(&d, 48)]), None);
    }

    #[test]
    fn our_server_is_not_sent_what_needs_every_layer() {
        let (d, _) = package("blood-kicad-cli", &[]);
        let (pro, deep) = (d.path().join("b48.kicad_pro").to_string_lossy().into_owned(), d.path().join("b48.kicad_pcb").to_string_lossy().into_owned());
        let doc = |n: usize| json!({"type": "DOCTYPE_PCB", "board_filename": format!("b{n}.kicad_pcb")});
        let all = [
            ("kiapi.board.commands.RefillZones", "board"), ("kiapi.board.tasks.StartDrcTask", "board"), ("kiapi.board.tasks.StartRefillZonesTask", "board"),
            ("kiapi.common.commands.SaveDocument", "document"), ("kiapi.backplane.SaveFootprintToLibrary", "board"), ("kiapi.backplane.ExportAssemblyStep", "board"),
        ];
        for (ty, key) in all {
            assert!(ipc_refused(true, &[], &pro, &deep, ty, &json!({key: doc(48)})).is_some(), "{ty}");
            assert_eq!(ipc_refused(true, &[], &pro, &deep, ty, &json!({key: doc(32)})), None, "the board the command names counts");
            assert_eq!(ipc_refused(true, &[CAP.into()], &pro, &deep, ty, &json!({key: doc(48)})), None);
            assert_eq!(ipc_refused(false, &[], &pro, &deep, ty, &json!({key: doc(48)})), None);
        }
        let job = "kiapi.board.jobs.RunBoardJobExportGerbers";
        assert!(ipc_refused(true, &[], &pro, &pro, job, &json!({"job_settings": {"document": doc(34)}})).is_some());
        assert!(ipc_refused(true, &[], &pro, &pro, "kiapi.backplane.RunBoardStructureExport3D", &json!({"job": {"job_settings": {"document": doc(34)}}})).is_some());
        // no document named: the path asked for, else the project's board
        for path in [&deep, &pro] { assert!(ipc_refused(true, &[], &pro, path, "kiapi.common.commands.BeginCommit", &json!({})).is_some()) }
        assert!(ipc_refused(true, &[], &pro, &pro, "kiapi.backplane.embed.RunChecks", &json!({"kind": "FK_PCB"})).is_some());
        // whatever may change it is refused, also one that is not known here
        for ty in ["kiapi.common.commands.CreateItems", "kiapi.common.commands.UpdateItems", "kiapi.common.commands.DeleteItems", "kiapi.common.commands.EndCommit", "kiapi.common.commands.SaveCopyOfDocument",
            "kiapi.board.commands.MoveItems", "kiapi.board.commands.ImportNetlist", "kiapi.board.commands.ImportSpecctraSession", "kiapi.board.commands.SetBoardEnabledLayers", "kiapi.board.commands.UpdateBoardStackup", "kiapi.board.commands.GetConnectedItems",
            "kiapi.backplane.plan.RoutePlan", "kiapi.backplane.SomethingNew", "PcbRunDrc", "StreamIncrementalDrc", "CommitRoute"] {
            for (path, msg) in [(&deep, json!({})), (&pro, json!({})), (&pro, json!({"header": {"document": doc(48)}})), (&pro, json!({"board": doc(48), "copper_layer_count": 4}))] {
                assert!(ipc_refused(true, &[], &pro, path, ty, &msg).is_some(), "{ty} {msg}");
            }
        }
        assert!(ipc_refused(true, &[], &pro, &deep.replace(".kicad_pcb", ".KICAD_PCB"), "kiapi.common.commands.BeginCommit", &json!({"document": doc(48)})).is_some());
        // reads, opening, closing, and the schematic beside it
        for ty in ["kiapi.common.commands.GetItems", "kiapi.common.commands.OpenDocument", "kiapi.common.commands.CloseDocument", "kiapi.common.commands.RevertDocument", "kiapi.backplane.GetCapabilities",
            "kiapi.common.commands.AddToSelection", "kiapi.board.commands.SetVisibleLayers", "kiapi.backplane.DeleteLibraryItems", "kiapi.backplane.sim.RunSimulation"] {
            for msg in [json!({}), json!({"document": doc(48)})] { assert_eq!(ipc_refused(true, &[], &pro, &deep, ty, &msg), None, "{ty}"); }
        }
        let end = |action: &str| ipc_refused(true, &[], &pro, &deep, "kiapi.common.commands.EndCommit", &json!({"action": action, "message": "CMA_DROP"}));
        assert!(end("CMA_DROP").is_none() && end("CMA_COMMIT").is_some());
        let sch = deep.replace("_pcb", "_sch");
        for msg in [json!({}), json!({"document": {"type": "DOCTYPE_SCHEMATIC"}}), json!({"header": {"document": {"sheet_path": {"path": []}}}})] {
            for ty in ["kiapi.common.commands.BeginCommit", "kiapi.common.commands.SaveDocument"] { assert_eq!(ipc_refused(true, &[], &pro, &sch, ty, &msg), None) }
        }
        assert_eq!(ipc_refused(true, &[], &pro, &pro, "kiapi.backplane.embed.RunChecks", &json!({"kind": "FK_SCH"})), None);
        for ty in ["kiapi.backplane.AnnotateSchematic", "kiapi.schematic.jobs.RunSchematicJobExportPdf"] { assert_eq!(ipc_refused(true, &[], &pro, &pro, ty, &json!({})), None, "{ty}") }
        assert!(ipc_refused(true, &[], &pro, &sch, "kiapi.common.commands.UpdateBoardFromSchematic", &json!({"document": {"type": "DOCTYPE_SCHEMATIC"}})).is_some());
        // sent without saying where: only what names a board is looked at
        assert_eq!(ipc_refused(true, &[], &pro, "", "kiapi.common.commands.BeginCommit", &json!({})), None);
        for (ty, msg) in [("kiapi.backplane.embed.RunChecks", json!({"kind": "FK_PCB"})), ("kiapi.common.commands.SaveDocument", json!({"document": doc(48)})), ("kiapi.backplane.coedit.EditCustomRules", json!({"board": {}}))] {
            assert!(ipc_refused(true, &[], &pro, "", ty, &msg).is_some(), "{ty}");
        }
    }

    #[test]
    fn a_server_that_does_not_open_the_board_is_not_started() {
        let (d, _) = package("blood-kicad-cli", &[]);
        let pro = |n: &str| d.path().join(format!("{n}.kicad_pro")).to_string_lossy().into_owned();
        let at = |v: &str, caps: &[String], n: &str| start_refused(caps, || v.into(), &pro(n));
        for v in ["10.99.0-bp.18.8", "10.99.0-bp.18.10", "10.99.0-bp.19"] {
            let why = at(v, &[], "b48").unwrap();
            assert!(why.contains("48 copper layers") && why.contains("cannot be read") && why.contains("Regular KiCad") && !why.contains("edit the file"), "{why}");
            assert_eq!(at(v, &[CAP.into()], "b48"), None);
            for n in ["b32", "none"] { assert_eq!(at(v, &[], n), None) }
        }
        for v in ["10.99.0-bp.18.6", "10.99.0-bp.18.7"] { assert_eq!(at(v, &[], "b48"), None, "{v} reads it") }
    }

    /// The project p.kicad_pro whose board is main.kicad_pcb.
    #[test]
    fn a_projects_board_may_have_another_name() {
        let d = tmp::dir("deep");
        std::fs::write(d.path().join("p.kicad_pro"), "{}").unwrap();
        let pro = d.path().join("p.kicad_pro").to_string_lossy().into_owned();
        let begin = || ipc_refused(true, &[], &pro, &pro, "kiapi.common.commands.BeginCommit", &json!({}));
        assert_eq!(begin(), None);
        std::fs::write(d.path().join("main.kicad_pcb"), board(34)).unwrap();
        assert!(begin().is_some());
    }

    #[test]
    fn a_board_is_not_raised_past_what_our_server_knows() {
        let set = |n: u64| ipc_refused(true, &[], "/p/a.kicad_pro", "/p/a.kicad_pcb", "kiapi.board.commands.SetBoardEnabledLayers", &json!({"board": {}, "copper_layer_count": n}));
        assert_eq!(set(32), None);
        assert!(set(34).unwrap().contains("would give the board 34 copper layers"));
        for odd in [json!("34"), json!([34]), json!(34.5), json!(true)] { assert!(ipc_refused(true, &[], "/p/a.kicad_pro", "/p/a.kicad_pcb", "kiapi.board.commands.SetBoardEnabledLayers", &json!({"copper_layer_count": odd})).is_some(), "{odd}"); }
        let stack = |n: usize| ipc_refused(true, &[], "/p/a.kicad_pro", "/p/a.kicad_pcb", "kiapi.board.commands.UpdateBoardStackup", &json!({"stackup": {"layers": (0..n).flat_map(|i| [json!({"layer": format!("BL_In{i}_Cu")}), json!({"layer": "BL_UNDEFINED"})]).collect::<Vec<_>>()}}));
        assert_eq!(stack(32), None);
        assert!(stack(34).is_some());
    }
}
