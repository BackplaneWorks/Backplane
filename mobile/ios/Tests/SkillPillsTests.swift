// SkillPills (the reference pill rules: `@bot >thread %project #room &model ~machine $skill`) against the clients' shared cases, test/fixtures/skill_pills.json, read from the path given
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

let menu = CommandMenu(start: 5, end: 10, hint: "", showError: nil, mentions: nil, error: nil,
                       items: [.init(label: "", desc: "", insert: "\"A B\" ")])
let edit = menu.pick("/cmd part tail", 0)
check(edit?.0 == "/cmd \"A B\" tail" && edit?.1 == 11, "positional completion", edit as Any)
check(menu.pick("/cmd", 0) == nil, "stale completion", 0)

for prefix in ["", "hello ", "$first ", "%proj ", "@bot ", "🧭\n", "(", "word,"] {
    for sigil in "@>%#&~$" {
        let draft = prefix + String(sigil) + "follow"
        let token = MentionToken.at(draft, NSRange(location: prefix.utf16.count + 1, length: 0))
        check(token?.sigil == String(sigil) && token?.query == "", draft, token?.sigil ?? "")
    }
}

func query(_ text: String, _ caret: Int? = nil) -> MentionToken? {
    MentionToken.at(text, NSRange(location: caret ?? text.utf16.count, length: 0))
}
for text in ["user@example.com", "100%off", "$a.b", "~/src", "~user/src", "link~id", "~~strike~~"] {
    check(query(text) == nil, text, "invalid trigger")
}
for (text, caret, word, expected) in [("~mac.lo %project &claude/opus", 7, "~studio", "~studio %project &claude/opus"), ("@bob.x later", 3, "@bot", "@bot later"), ("$kag,", 2, "$skill", "$skill ,")] {
    check(query(text, caret)?.completing(text, with: word).text == expected, text, expected)
}
let picked = query("$")!.completing("$", with: "$first").text
let second = picked + "%"
let nextQuery = second + " ~"
check(query(second)?.sigil == "%" && query(nextQuery)?.sigil == "~", nextQuery, "new token")
check(query(nextQuery)?.range.lowerBound == query(nextQuery + "w")?.range.lowerBound, nextQuery, "same token")
for name in ["müller", "Привет", "日本", "한글"] { check(query("see @" + name)?.query == name, name, "a name in another script") }
check(query("@müller!") == nil, "@müller!", "ends at a sign")

// the $name words of a text
for c in cases("tokens") {
    let want = (c["want"] as! [[Any]]).map { PillToken(start: int($0[0]), end: int($0[1]), word: str($0[2])) }
    let got = SkillPills.skillTokens(str(c["text"]))
    check(got == want, "tokens \(str(c["text"]))", got)
}
// the words of the other sigils, and all of them together
func tokens(_ v: Any?) -> [PillToken] { (v as! [[Any]]).map { PillToken(start: int($0[0]), end: int($0[1]), word: str($0[2])) } }
for c in cases("words") { let got = SkillPills.refTokens(str(c["text"])); check(got == tokens(c["want"]), "words \(str(c["text"]))", got) }
for c in cases("all") { let got = SkillPills.pillTokens(str(c["text"])); check(got == tokens(c["want"]), "all \(str(c["text"]))", got) }
// a text with `$` words only: the same words
for c in cases("tokens") where str(c["text"]).rangeOfCharacter(from: CharacterSet(charactersIn: "@>%#&~")) == nil {
    let got = SkillPills.pillTokens(str(c["text"])); check(got == tokens(c["want"]), "all, of a text with $ words only: \(str(c["text"]))", got)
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
for k in ["tokens", "words", "all", "live", "pills", "nearest", "caret", "selection", "backspace", "delete", "step"] { check(!cases(k).isEmpty, "the fixture has \(k) cases", "") }

// offsets are UTF-16 units past text that is not ASCII (a kanji is one unit, an emoji two)
check(SkillPills.skillTokens("日本語 $pdf と") == [PillToken(start: 4, end: 8, word: "$pdf")], "UTF-16 offsets after kanji", SkillPills.skillTokens("日本語 $pdf と"))
check(SkillPills.skillTokens("😀 $pdf") == [PillToken(start: 3, end: 7, word: "$pdf")], "UTF-16 offsets after an emoji", SkillPills.skillTokens("😀 $pdf"))
check(SkillPills.pillTokens("日本語 >スレ と @bub、$pdf") == [PillToken(start: 4, end: 7, word: ">スレ"), PillToken(start: 10, end: 19, word: "@bub、$pdf")], "the other sigils' words past kanji", SkillPills.pillTokens("日本語 >スレ と @bub、$pdf"))
check(SkillPills.refTokens("😀 (%lab)") == [PillToken(start: 4, end: 8, word: "%lab")], "UTF-16 offsets of a project's word after an emoji", SkillPills.refTokens("😀 (%lab)"))
check(SkillPills.nextLive(nil, "plain", "plainer", 7) == nil && SkillPills.pillTokens("no sigil here").isEmpty, "a text without a sigil has no word", "")
// a text that differs only in how a letter is composed is another text (String == calls the two equal): a change outside the word ends it
check(SkillPills.nextLive(2, "e\u{301} $pdf", "\u{e9} $pdf", 6) == nil, "texts are compared by their UTF-16 units", "")

// what the composer asks the hub about: the words it has no answer for, each once
check(SkillPills.unknown("use $pdf and $made-up, $pdf $HOME", known: { $0 == "$HOME" }) == ["$pdf", "$made-up"], "unknown words, each once", "")
check(SkillPills.unknown("no words", known: { _ in false }).isEmpty, "no words: nothing to ask", "")
check(SkillPills.unknown("ask @bub, (>fix-lag) on %lab with $pdf and @bub", known: { $0 == "%lab" }) == ["@bub", ">fix-lag", "$pdf"], "unknown words of every sigil, each once", "")

// the pieces of a sent message: text, then each occurrence of a ref's word as a pill
let refs = ["$pdf": "ok", "$made-up": "missing"]
let parts = SkillPills.pieces("use $pdf, $made-up and $pdf $HOME", known: { refs[$0] != nil })
check(parts.map(\.text) == ["use ", "$pdf", ", ", "$made-up", " and ", "$pdf", " $HOME"], "pieces in order", parts)
check(parts.map(\.pill) == [false, true, false, true, false, true, false], "which pieces are pills", parts.map(\.pill))
check(SkillPills.pieces("plain", known: { _ in true }).map(\.text) == ["plain"], "a text without words is one piece", "")
check(SkillPills.pieces("", known: { _ in true }).isEmpty, "no text: no pieces", "")

// every kind's word is a piece of its own, in the order written; a word with no ref stays in the text around it
let mixed = SkillPills.pieces("ask @bub (>fix-lag) on %lab, #ops with &claude/opus on ~desk: $pdf, @ghost", known: { $0 != "@ghost" })
check(mixed.filter(\.pill).map(\.text) == ["@bub", ">fix-lag", "%lab", "#ops", "&claude/opus", "~desk", "$pdf"], "pieces of every kind", mixed)
check(mixed.map(\.text).joined() == "ask @bub (>fix-lag) on %lab, #ops with &claude/opus on ~desk: $pdf, @ghost" && mixed.last?.text == ", @ghost", "the pieces are the whole text", mixed)
check(mixed.allSatisfy { p in !p.pill || p.start == ("ask @bub (>fix-lag) on %lab, #ops with &claude/opus on ~desk: $pdf, @ghost" as NSString).range(of: p.text).location }, "each pill piece's start", mixed)

check(SkillPills.machineScope("use %boards on ~west &model") == "%boards ~west", "a trailing machine changes the project", "")
check(SkillPills.machineScope("%boards") == "", "local scope again after deletion", "")
print("skill pills: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
