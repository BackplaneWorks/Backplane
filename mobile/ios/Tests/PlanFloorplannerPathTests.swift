// Windows drive and UNC path resolution in PlanFloorplannerLogic.resolveMgmtProject.
// Compiled with PlanFloorplannerModel.swift alone via scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

check(PlanNoteDraft.afterSuccess(pageError: "refused", noteError: "refused").isEmpty, "retry clears the note error behind the sheet")
check(PlanNoteDraft.afterSuccess(pageError: "another error", noteError: "refused") == "another error", "retry preserves unrelated errors")
let refusal = await PlanFloorplannerLogic.actionFailure {
    throw NSError(domain: "plan", code: 1, userInfo: [NSLocalizedDescriptionKey: "not allowed"])
}
check(refusal == "not allowed", "a refused plan button gives the hub's reason")
let accepted = await PlanFloorplannerLogic.actionFailure {}
check(accepted == nil, "successful plan actions have no error")
var note = PlanNoteDraft(text: "  keep clear ", busy: true)
check(!note.finish(error: "refused") && note.text == "  keep clear " && !note.busy && note.problem == "refused", "refusal preserves draft for retry")
check(note.finish(error: nil) && note.text.isEmpty && note.problem.isEmpty, "dismiss on acceptance")

let labels = PlanFloorplannerLogic.layoutLabels(
    parts: [0.0, 10.9, 11.1, 40].enumerated().map { i, y in PlanPartBox(r: "R"+String(i), b: [-10,y-5,10,y+5]) },
    cam: PlanCamera(scale: 1, cx: 0, cy: 0), width: 200, height: 200, pinned: ["R0"],
    blocked: [CGRect(x: 90, y: 120, width: 20, height: 50)])
check(labels.map(\.text) == ["R0", "R2"], "near overlaps and tall obstacles still block labels", labels)
do {
    let winRoot = "C:\\work\\proj"
    let bsBoard = PlanBoardRef(
        value: "C:\\work\\proj\\boards\\main\\main.kicad_pcb",
        pcb: "C:\\work\\proj\\boards\\main\\main.kicad_pcb",
        sch: "C:\\work\\proj\\boards\\main\\main.kicad_sch",
        project: "C:\\work\\proj\\boards\\main\\main.kicad_pro"
    )
    let gotBs = PlanFloorplannerLogic.resolveMgmtProject(
        targetPath: "C:\\work\\proj\\boards\\main\\main.kicad_pcb",
        selectedBoard: bsBoard,
        boards: [bsBoard],
        root: winRoot
    )
    check(gotBs == "C:/work/proj/boards/main/main.kicad_pro", "Windows backslash path resolves without prepending root", gotBs)

    let gotFs = PlanFloorplannerLogic.resolveMgmtProject(
        targetPath: "C:/work/proj/boards/main/main.kicad_pcb",
        selectedBoard: bsBoard,
        boards: [bsBoard],
        root: winRoot
    )
    check(gotFs == "C:/work/proj/boards/main/main.kicad_pro", "Windows forward-slash path resolves without prepending root", gotFs)

    let uncBoard = PlanBoardRef(
        value: "\\\\server\\share\\proj\\b.kicad_pcb",
        pcb: "\\\\server\\share\\proj\\b.kicad_pcb",
        sch: "\\\\server\\share\\proj\\b.kicad_sch",
        project: "\\\\server\\share\\proj\\b.kicad_pro"
    )
    let gotUnc = PlanFloorplannerLogic.resolveMgmtProject(
        targetPath: "\\\\server\\share\\proj\\b.kicad_pcb",
        selectedBoard: uncBoard,
        boards: [uncBoard],
        root: "\\\\server\\share\\proj"
    )
    check(gotUnc == "//server/share/proj/b.kicad_pro", "UNC path resolves without prepending root", gotUnc)
}

let memo = PlanPanelMemo()
let firstPanel = Data(#"{"revision":3,"pro":"a"}"#.utf8)
let otherPanel = Data(#"{"revision":3,"pro":"b"}"#.utf8)
check(memo.read(firstPanel)?.pro == "a" && memo.read(firstPanel)?.pro == "a", "reuse unchanged bytes")
check(memo.read(otherPanel)?.pro == "b", "same revision with other bytes replaces panel")
check(memo.read(Data()) == nil && memo.read(firstPanel)?.pro == "a", "invalid panel never serves old contents")
print("plan floorplanner paths: \(passed) passed, \(failed) failed"); exit(failed == 0 ? 0 : 1)
