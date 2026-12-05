// SkillPills (the `$skill` pill rules) against the clients' shared cases, test/fixtures/skill_pills.json, read from the path given
// as the first argument; checked as web/test/skill-pills.test.ts checks them. Compiled with Backplane/SkillPills.swift alone,
// outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

let path = CommandLine.arguments.dropFirst().first ?? "test/fixtures/skill_pills.json"
let f = try! JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: path))) as! [String: Any]
var failed = 0, passed = 0
func check(_ ok: Bool, _ name: Any?, _ got: Any) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name ?? "?"): got \(got)") } }
func int(_ v: Any?) -> Int { (v as? NSNumber)?.intValue ?? 0 }
func opt(_ v: Any?) -> Int? { (v as? NSNumber)?.intValue }
func str(_ v: Any?) -> String { v as? String ?? "" }
func cases(_ k: String) -> [[String: Any]] { f[k] as! [[String: Any]] }
func pills(_ v: Any?) -> [PillRange] { (v as? [[Any]] ?? []).map { PillRange(int($0[0]), int($0[1])) } }
func range(_ v: Any?) -> PillRange? { (v as? [Any]).map { PillRange(int($0[0]), int($0[1])) } }
func name(_ c: [String: Any]) -> String { c["why"] as? String ?? String(describing: c) }

// the $name words of a text
for c in cases("tokens") {
    let want = (c["want"] as! [[Any]]).map { PillToken(start: int($0[0]), end: int($0[1]), word: str($0[2])) }
    let got = SkillPills.skillTokens(str(c["text"]))
    check(got == want, "tokens \(str(c["text"]))", got)
}
// the word being typed stays text
for c in cases("live") {
    let got = SkillPills.nextLive(opt(c["prev"]), str(c["old"]), str(c["new"]), int(c["caret"]))
    check(got == opt(c["want"]), "live: \(name(c))", got as Any)
}
// which words are pills
for c in cases("pills") {
    let known = Set(c["known"] as! [String])
    let got = SkillPills.pillRanges(str(c["text"]), known: known.contains, live: opt(c["live"]))
    check(got == pills(c["want"]), "pills \(str(c["text"]))", got)
}
// the caret and the selection treat a pill as one thing
for c in cases("nearest") { let got = SkillPills.snapNearest(pills(c["pills"]), int(c["at"])); check(got == int(c["want"]), "nearest \(name(c))", got) }
for c in cases("caret") { let got = SkillPills.snapCaret(pills(c["pills"]), int(c["prev"]), int(c["next"])); check(got == int(c["want"]), "caret: \(name(c))", got) }
for c in cases("selection") { let got = SkillPills.snapSelection(pills(c["pills"]), int(c["start"]), int(c["end"])); check(got == range(c["want"]), "selection \(name(c))", got) }
for c in cases("backspace") { let got = SkillPills.backspaceRange(pills(c["pills"]), int(c["caret"])); check(got == range(c["want"]), "backspace \(name(c))", got as Any) }
for c in cases("delete") { let got = SkillPills.deleteRange(pills(c["pills"]), int(c["caret"])); check(got == range(c["want"]), "delete \(name(c))", got as Any) }
for c in cases("step") { let got = SkillPills.stepOver(pills(c["pills"]), int(c["caret"]), int(c["dir"])); check(got == opt(c["want"]), "step \(name(c))", got as Any) }
for k in ["tokens", "live", "pills", "nearest", "caret", "selection", "backspace", "delete", "step"] { check(!cases(k).isEmpty, "the fixture has \(k) cases", "") }

// offsets are UTF-16 units past text that is not ASCII (a kanji is one unit, an emoji two)
check(SkillPills.skillTokens("日本語 $pdf と") == [PillToken(start: 4, end: 8, word: "$pdf")], "UTF-16 offsets after kanji", SkillPills.skillTokens("日本語 $pdf と"))
check(SkillPills.skillTokens("😀 $pdf") == [PillToken(start: 3, end: 7, word: "$pdf")], "UTF-16 offsets after an emoji", SkillPills.skillTokens("😀 $pdf"))
// a text that differs only in how a letter is composed is another text (String == calls the two equal): a change outside the word ends it
check(SkillPills.nextLive(2, "e\u{301} $pdf", "\u{e9} $pdf", 6) == nil, "texts are compared by their UTF-16 units", "")

// what the composer asks the hub about: the words it has no answer for, each once
check(SkillPills.unknown("use $pdf and $made-up, $pdf $HOME", known: { $0 == "$HOME" }) == ["$pdf", "$made-up"], "unknown words, each once", "")
check(SkillPills.unknown("no words", known: { _ in false }).isEmpty, "no words: nothing to ask", "")

// the pieces of a sent message: text, then each occurrence of a ref's word as a pill
let refs = ["$pdf": "ok", "$made-up": "missing"]
let parts = SkillPills.pieces("use $pdf, $made-up and $pdf $HOME", known: { refs[$0] != nil })
check(parts.map(\.text) == ["use ", "$pdf", ", ", "$made-up", " and ", "$pdf", " $HOME"], "pieces in order", parts)
check(parts.map(\.pill) == [false, true, false, true, false, true, false], "which pieces are pills", parts.map(\.pill))
check(SkillPills.pieces("plain", known: { _ in true }).map(\.text) == ["plain"], "a text without words is one piece", "")
check(SkillPills.pieces("", known: { _ in true }).isEmpty, "no text: no pieces", "")

print("skill pills: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
