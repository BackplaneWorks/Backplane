import Foundation

// swiftc DesignReview.swift main.swift (scripts/mobile/ios-unit-tests.sh): hierarchical schematic sub-sheet
// parsing, hit-testing, multi-level parent/child navigation, multi-instance disambiguation, inspector target
// resolution, and cross-platform (Windows + POSIX + parent-relative) path handling.
var failed = 0
func check(_ ok: Bool, _ what: String) { if !ok { failed += 1; print("FAIL", what) } }

let multiRows = [
    "0\t0\tmain.kicad_sch\t/proj/main.kicad_sch",
    "1\t0\tPower\t/proj/sub/power.kicad_sch",
    "2\t0\tRegulators\t/proj/sub/../shared/reg.kicad_sch",
    "2\t1\tLoopBack\t/proj/main.kicad_sch",
    "1\t0\tChannel A\t/proj/ch.kicad_sch",
    "1\t0\tChannel B\t/proj/ch.kicad_sch",
].joined(separator: "\n")

let multiBoxes = [
    "/proj/main.kicad_sch\t10 20 60 50\t70 20 120 50\t70 60 120 90",
    "/proj/sub/power.kicad_sch\t45 45 15 25\t50 25 80 45",
].joined(separator: "\n")

let multiRefs = "/proj/sub/power.kicad_sch\tU1\tR1"

// 1. Pre-order parsing, parent-relative path cleaning, normalized min/max bounding boxes in um
do {
    let sheets = DSheet.rows(multiRows, boxes: multiBoxes, refs: multiRefs)
    check(sheets.count == 6, "parsed 6 rows: \(sheets.count)")
    check(sheets[1].boxUm == [10_000, 20_000, 60_000, 50_000], "Power box um: \(String(describing: sheets[1].boxUm))")
    check(sheets[2].file == "/proj/shared/reg.kicad_sch", "cleaned parent-relative file: \(sheets[2].file)")
    check(sheets[2].boxUm == [15_000, 25_000, 45_000, 45_000], "reversed box normalized: \(String(describing: sheets[2].boxUm))")
    check(sheets[1].refs.contains("U1"), "refs parsed")
    check(sheets[4].id != sheets[5].id, "distinct multi-instance ids")

    // Direct child filtering excludes cycles and respects instanceId
    let rootKids = DSheet.children(sheets, of: "/proj/main.kicad_sch", root: "/proj")
    check(rootKids.map(\.name) == ["Power", "Channel A", "Channel B"], "root kids: \(rootKids.map(\.name))")
    let powerKids = DSheet.children(sheets, of: "/proj/sub/power.kicad_sch", instanceId: sheets[1].id, root: "/proj")
    check(powerKids.map(\.name) == ["Regulators"], "power kids excludes cycle: \(powerKids.map(\.name))")

    // Hit-testing picks smallest containing box
    let rootHits = rootKids.compactMap { c -> (String, [Float])? in c.boxUm.map { (c.id, $0) } }
    check(DSheet.pickHit(rootHits, xUm: 30_000, yUm: 35_000) == sheets[1].id, "hit Power")
    check(DSheet.pickHit(rootHits, xUm: 90_000, yUm: 35_000) == sheets[4].id, "hit Channel A")
    check(DSheet.pickHit(rootHits, xUm: 90_000, yUm: 75_000) == sheets[5].id, "hit Channel B")
    check(DSheet.pickHit(rootHits, xUm: 5_000, yUm: 5_000) == nil, "miss outside boxes")

    let ov = DSheet.rows("0\t0\tr\t/p/r.kicad_sch\n1\t0\tBig\t/p/big.kicad_sch\n1\t0\tSmall\t/p/small.kicad_sch", boxes: "/p/r.kicad_sch\t0 0 100 100\t20 20 40 40")
    let ovHits = DSheet.children(ov, of: "/p/r.kicad_sch").compactMap { c -> (String, [Float])? in c.boxUm.map { (c.id, $0) } }
    check(DSheet.pickHit(ovHits, xUm: 30_000, yUm: 30_000) == ov[2].id, "smallest overlapping box wins")
    check(DSheet.pickHit(ovHits, xUm: 5_000, yUm: 5_000) == ov[1].id, "outer box hit outside inner")
}

// 2. Multi-level parent navigation and multi-instance active resolution
do {
    let sheets = DSheet.rows(multiRows, boxes: multiBoxes)
    let reg = DSheet.active(sheets, path: "/proj/shared/reg.kicad_sch", root: "/proj")
    check(reg?.id == sheets[2].id, "active Regulators")
    let p1 = reg.flatMap { DSheet.parent(sheets, of: $0) }
    check(p1?.id == sheets[1].id, "Regulators parent is Power")
    let p0 = p1.flatMap { DSheet.parent(sheets, of: $0) }
    check(p0?.id == sheets[0].id, "Power parent is top")
    check(p0.flatMap { DSheet.parent(sheets, of: $0) } == nil, "top has no parent")

    let chB = DSheet.active(sheets, path: "/proj/ch.kicad_sch", instanceId: sheets[5].id, root: "/proj")
    check(chB?.id == sheets[5].id, "instance disambiguates Channel B")
}

// 3. Inspector Open sheet target resolution + Windows paths + escape rejection
do {
    let sheets = DSheet.rows(multiRows, boxes: multiBoxes)
    let t1 = DSheet.sheetTarget(info: "sheet;name=Channel B;file=ch.kicad_sch", sheets: sheets, currentFile: "/proj/main.kicad_sch", root: "/proj")
    check(t1 == sheets[5].id, "card target Channel B: \(String(describing: t1))")
    let t2 = DSheet.sheetTarget(info: "sheet;name=Regulators;file=../shared/reg.kicad_sch", sheets: sheets, currentFile: "/proj/sub/power.kicad_sch", instanceId: sheets[1].id, root: "/proj")
    check(t2 == sheets[2].id, "card target parent-relative: \(String(describing: t2))")
    let evil = DSheet.sheetTarget(info: "sheet;name=Evil;file=../../etc/passwd.kicad_sch", sheets: sheets, currentFile: "/proj/sub/power.kicad_sch", root: "/proj")
    check(evil == nil, "escape outside root rejected")
    let sym = DSheet.sheetTarget(info: "symbol;ref=R1;value=10k", sheets: sheets, currentFile: "/proj/main.kicad_sch", root: "/proj")
    check(sym == nil, "non-sheet card returns nil")

    let winSheets = DSheet.rows("0\t0\tmain.kicad_sch\tC:\\proj\\main.kicad_sch\n1\t0\tIO\tC:\\proj\\sub\\io.kicad_sch", boxes: "C:\\proj\\main.kicad_sch\t10 10 50 40")
    let winKids = DSheet.children(winSheets, of: "C:\\proj\\main.kicad_sch", root: "C:\\proj")
    check(winKids.count == 1 && winKids[0].file == "C:/proj/sub/io.kicad_sch", "Windows sheet paths normalized")
    let wt = DSheet.sheetTarget(info: "sheet;name=IO;file=sub\\io.kicad_sch", sheets: winSheets, currentFile: "C:\\proj\\main.kicad_sch", root: "C:\\proj")
    check(wt == winSheets[1].id, "Windows inspector target resolved")
}

// 4. Per-root DesignHierarchy scoping, generation ordering, and reconnect reset
do {
    var h = DesignHierarchy()
    h.receive(["slot": "", "root": "/projA", "gen": "5", "rows": multiRows, "boxes": multiBoxes, "refs": multiRefs])
    check(h.sheets(root: "/projA", top: "/proj/main.kicad_sch").count == 6, "projA rows stored")
    check(h.sheets(root: "/projB", top: "/proj/main.kicad_sch").isEmpty, "projB isolated")
    // Stale older gen ignored
    h.receive(["slot": "", "root": "/projA", "gen": "2", "rows": "0\t0\told\t/proj/old.kicad_sch", "boxes": "", "refs": ""])
    check(h.sheets(root: "/projA", top: "/proj/main.kicad_sch").count == 6, "stale gen ignored")
    // Non-empty slot ignored
    h.receive(["slot": "tile1", "root": "/projA", "gen": "9", "rows": "0\t0\ttile\t/proj/tile.kicad_sch", "boxes": "", "refs": ""])
    check(h.sheets(root: "/projA", top: "/proj/main.kicad_sch").count == 6, "non-empty slot ignored")
    // Reconnect resets generation floor
    h.resetGenerations()
    h.receive(["slot": "", "root": "/projA", "gen": "1", "rows": "0\t0\tfresh\t/proj/fresh.kicad_sch", "boxes": "", "refs": ""])
    check(h.sheets(root: "/projA", top: "/proj/fresh.kicad_sch").count == 1, "gen=1 accepted after reset")
}

if failed > 0 { exit(1) }
print("DesignReviewTests: all passed")
