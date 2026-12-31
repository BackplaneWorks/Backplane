// The System tab's list (Backplane/ViewerSystem.swift) against the hub's `viewer.files` reply (`systems`), and its tab from `viewer.rail`.
// Compiled with ViewerSystem.swift, ViewerRail.swift and the catalog, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

Tr.lang = "en"
let systems = try! JSONDecoder().decode([DBoardSystem].self, from: Data("""
[{"title":"Stack","sch":"sys.kicad_mbsch","asm":"3d/sys.kicad_mbasm","asm_missing":true,"asm_rel":"3d/sys.kicad_mbasm",
              "unread":[{"file":"a.kicad_mbsch","why":"cut"},{"file":"b.kicad_mbasm","why":"other"},{"file":"c.kicad_mbasm","why":"closed"}],
              "boards":[{"title":"Main","path":"main/main.kicad_pcb","rel":"main/main.kicad_pcb","placed":2},
                {"title":"Gone","path":"gone/gone.kicad_pcb","rel":"","missing":true},
                {"title":"Far","path":"../far/far.kicad_pcb","rel":"","outside":true},
                {"title":"Odd","path":"odd.kicad_pcb"}]},
              {"title":"Bare","sch":"bare.kicad_mbsch"}]
""".utf8))
let b = systems[0].boards
check(b.map(\.opens) == [true, false, false, false], "only a board that is there and in the project opens", b.map(\.opens))
check(b.map(\.name) == ["Main ×2", "Gone", "Far", "Odd"], "names", b.map(\.name))
check(b.map(\.note) == ["", "Missing", "Outside this project's folder", ""], "notes", b.map(\.note))
check(b[1].path == "gone/gone.kicad_pcb", "a missing board keeps its path", b[1].path)
check(systems[0].paths == "sys.kicad_mbsch · 3d/sys.kicad_mbasm", "paths", systems[0].paths)
check(systems.map(\.asmRel) == ["3d/sys.kicad_mbasm", ""], "the assembly opens by its path, and not from a hub that sends none", systems.map(\.asmRel))
check(systems[0].troubles == [
    "a.kicad_mbsch could not be read: the file is not complete",
    "b.kicad_mbasm could not be read: it is not a multi-board file KiCad can read",
    "c.kicad_mbasm could not be read: it cannot be opened",
    "The 3D assembly is missing: 3d/sys.kicad_mbasm",
], "each file that cannot be read says why", systems[0].troubles)
check(systems[1].troubles.isEmpty && systems[1].boards.isEmpty && systems[1].paths == "bare.kicad_mbsch", "a schematic alone", systems[1])

// Two schematics of one project with the same three boards. That the rows are drawn is not seen here: DataSystemTab is not in this build.
let same = #"[{"title":"Main","path":"m/m.kicad_pcb","rel":"m/m.kicad_pcb"},{"title":"IMU","path":"i/i.kicad_pcb","rel":"i/i.kicad_pcb"},{"title":"Power","path":"p/p.kicad_pcb","rel":"p/p.kicad_pcb"}]"#
let two = try! JSONDecoder().decode([DBoardSystem].self, from: Data(#"[{"title":"S","sch":"a.kicad_mbsch","boards":\#(same)},{"title":"S","sch":"b.kicad_mbsch","boards":\#(same)}]"#.utf8))
check(two.map(\.boards.count) == [3, 3] && two[0].boards == two[1].boards, "each system keeps its boards", two)
let ids = two.enumerated().flatMap { i, s in s.boards.map { $0.rowId(system: i) } }
check(ids.count == 6 && Set(ids).count == 6, "a row's id is its own in both systems", ids)

let rail = try! JSONDecoder().decode(DViewerRailReply.self, from: Data("""
{"rail":[{"id":"mech","label":"Mech","group":"design","state":"off"},{"id":"system","label":"System","group":"design","state":"off"}],"has":{"system":true}}
""".utf8))
check(ViewerRail.phoneTabs(rail.rail, gerbersSupported: false).map(\.tab) == ["Mech", "System"], "the tab is there when the hub lists it")
check(rail.has?.available("System") == true, "has.system")
check(!DViewerRailHas(board: true, schematic: true, mech: true, gerbers: true).available("System"), "no system unless the hub says so")
check(!ViewerRail.watchesPlot("System") && !ViewerRail.fallbackTabs.contains { $0.tab == "System" }, "a list has no plot, and an older hub no tab")

print("viewer-system: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
