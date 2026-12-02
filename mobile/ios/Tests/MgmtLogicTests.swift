// Mgmt (the BOM and Checks panels' words: references that fit, counts and prices in short, a footprint's package, stock, a finding's parts, the
// filter). Compiled with Backplane/MgmtLogic.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh (CI's ios job). Android: DataMgmt.kt `Mgmt`.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
func eq(_ got: String, _ want: String, _ name: String) { check(got == want, "\(name) (want \(want))", got) }

eq(Mgmt.refsFit(["C2", "C4"], max: 18), "C2, C4", "references that fit are all shown")
eq(Mgmt.refsFit(["C2", "C4", "C37", "C101", "C102"], max: 12), "C2, C4 +3", "those that do not: how many more")
eq(Mgmt.refsFit(["C2", "C4", "C37", "C101"], max: 14), "C2, C4, C37 +1", "the count is of the ones left out")
eq(Mgmt.refsFit(["LONGREFERENCE1", "R2", "R3"], max: 6), "LONGREFERENCE1 +2", "the first is always shown")
eq(Mgmt.refsFit([], max: 18), "", "no references")

eq(Mgmt.abbrev(-1), "?", "an unknown count"); eq(Mgmt.abbrev(0), "0", "none"); eq(Mgmt.abbrev(999), "999", "under a thousand")
eq(Mgmt.abbrev(1000), "1k", "a thousand"); eq(Mgmt.abbrev(1500), "1.5k", "one decimal under ten thousand"); eq(Mgmt.abbrev(12400), "12k", "none above")
eq(Mgmt.abbrev(717_000), "717k", "hundreds of thousands"); eq(Mgmt.abbrev(1_060_770), "1.1M", "a million"); eq(Mgmt.abbrev(2_000_000), "2M", "a round million")
eq(Mgmt.abbrev(25_000_000), "25M", "tens of millions")

eq(Mgmt.money(1.2), "$1.20", "a price over a dollar"); eq(Mgmt.money(0.5), "$0.50", "cents keep two places"); eq(Mgmt.money(0.0029), "$0.0029", "a fraction of a cent")
eq(Mgmt.money(0.012), "$0.012", "three places"); eq(Mgmt.money(0), "$0.00", "nothing"); eq(Mgmt.money(12.346), "$12.35", "rounded to cents")

eq(Mgmt.pkg("Capacitor_SMD:C_0402_1005Metric"), "0402", "a chip size")
eq(Mgmt.pkg("Package_DFN_QFN:QFN-48-1EP_6x6mm_P0.4mm"), "QFN-48", "a family and its pin count")
eq(Mgmt.pkg("Package_TO_SOT_SMD:SOT-23"), "SOT-23", "SOT-23"); eq(Mgmt.pkg("SOIC-8_3.9x4.9mm_P1.27mm"), "SOIC-8", "no library")
eq(Mgmt.pkg("Package_BGA:BGA-256_17x17mm"), "BGA-256", "a BGA"); eq(Mgmt.pkg("Package_TO_SOT_SMD:TO-252-2"), "TO-252", "TO-252")
eq(Mgmt.pkg("Capacitor_THT:C_Disc_D5.0mm_W2.5mm_P5.00mm"), "C_Disc", "no named package: the first two words")
eq(Mgmt.pkg("Diode_THT:D_DO-35_SOD27_P7.62mm_Horizontal"), "D_DO-35", "a diode's"); eq(Mgmt.pkg(""), "", "no footprint")
eq(Mgmt.pkg("Package_SO:SOP-EP_3.9x4.9mm"), "SOP", "a family without a count")

check(Mgmt.stock(status: "", count: 5) == nil, "nothing to look up: no stock", "")
check(Mgmt.stock(status: "checking", count: -1) == Mgmt.Stock(kind: "checking", n: "…", tone: "faint"), "being checked", Mgmt.stock(status: "checking", count: -1) as Any)
check(Mgmt.stock(status: "unknown", count: -1) == Mgmt.Stock(kind: "unknown", n: "?", tone: "faint"), "not known", "")
check(Mgmt.stock(status: "out", count: -1) == Mgmt.Stock(kind: "out", n: "0", tone: "bad"), "out of stock is never negative", Mgmt.stock(status: "out", count: -1) as Any)
check(Mgmt.stock(status: "low", count: 12) == Mgmt.Stock(kind: "low", n: "12", tone: "warn"), "low", "")
check(Mgmt.stock(status: "in", count: 717_000) == Mgmt.Stock(kind: "ok", n: "717k", tone: "ok"), "in stock", "")

check(Mgmt.findingRefs("GND · SW3.1 · R4") == ["SW3", "R4"], "a finding's parts: a pin's part, not a net", Mgmt.findingRefs("GND · SW3.1 · R4"))
check(Mgmt.findingRefs("R4 · R4.2 · #PWR01") == ["R4", "#PWR01"], "each part once", Mgmt.findingRefs("R4 · R4.2 · #PWR01"))
check(Mgmt.findingRefs("") == [] && Mgmt.findingRefs("+3V3 · net-(U1-Pad3)") == [], "nets only: no parts", "")
check(Mgmt.findingRefs("U12A") == ["U12A"], "a unit letter", Mgmt.findingRefs("U12A"))

func m(_ q: String, dnp: Bool = false) -> Bool { Mgmt.matches(q, refs: ["C2", "C4"], value: "100nF", footprint: "Capacitor_SMD:C_0402_1005Metric", mpn: "CL05B104KO5NNNC", fab: "C1525", dnp: dnp) }
check(m("") && m("   "), "no filter: every line", "")
check(m("c4") && m("100NF") && m("0402") && m("cl05") && m("c1525"), "a word in the references, value, footprint, MPN or the fab's number, in any case", "")
check(m("c2 100nf") && !m("c2 10k"), "every word must be there", "")
check(m("dnp", dnp: true) && !m("dnp"), "dnp finds the parts not placed", "")

eq(Mgmt.tone(severity: "error"), "bad", "an error"); eq(Mgmt.tone(severity: "warning"), "warn", "a warning"); eq(Mgmt.tone(severity: "info"), "faint", "anything else")
eq(Mgmt.editSaid(undo: true, changed: 1, via: "kicad", undoIn: "kicad"), "gpui.mgmt.bom.putback", "an undo")
eq(Mgmt.editSaid(undo: false, changed: 0, via: "file", undoIn: ""), "gpui.mgmt.bom.nochange", "nothing changed")
eq(Mgmt.editSaid(undo: false, changed: 2, via: "kicad", undoIn: "kicad"), "gpui.mgmt.bom.inkicad", "into the open KiCad, undone there")
eq(Mgmt.editSaid(undo: false, changed: 2, via: "kicad", undoIn: ""), "gpui.mgmt.bom.inkicad.save", "into the open KiCad")
eq(Mgmt.editSaid(undo: false, changed: 2, via: "file", undoIn: ""), "gpui.mgmt.bom.saved.file", "into the saved schematic")
eq(Mgmt.badge(7), "7", "a badge"); eq(Mgmt.badge(120), "99+", "past two digits")
check(Mgmt.drawn == ["bom", "checks", "plan"], "the panels the phone draws", Mgmt.drawn)

print("MgmtLogic: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
