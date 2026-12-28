// An answer said while it is written: the same words as when it is said whole, once each, and silence where there must be silence. Text only, no sound.
import Foundation

var failed = 0
func check<T: Equatable>(_ got: T, _ want: T, _ name: String) { if got != want { failed += 1; print("FAIL \(name)\n  got  \(got)\n  want \(want)") } }
struct Dice: RandomNumberGenerator { var s: UInt64; mutating func next() -> UInt64 { s = s &* 6364136223846793005 &+ 1442695040888963407; return s ^ (s >> 29) } }
var dice = Dice(s: 41)

/// The places the hub cuts at: a line that is not indented after a blank one, outside code, and never between a heading and what stands under it.
func starts(_ text: String) -> [String] {
    var out: [String] = [], code = false, head = false, blank = false, held: [String] = []
    for l in text.components(separatedBy: "\n") {
        if blank, !code, !head, !l.isEmpty, !l.hasPrefix(" ") { out.append(held.joined(separator: "\n").trimmingCharacters(in: .newlines)) }
        if l.hasPrefix("```") { code.toggle() }
        if !l.isEmpty { head = !code && l.hasPrefix("#") }
        blank = l.isEmpty; held.append(l)
    }
    return out
}
/// Everything said of `text` when it comes in these steps. `slow`: the voice is still busy for that many of them.
func say(_ text: String, _ steps: [String], slow: Int = 0) -> [String] {
    var a = SpokenAnswer(), out: [String] = [], busy = 0
    func turn() { if case .say(let t) = a.next(hidden: false) { out.append(t); busy = slow } }
    for s in steps { a.grew(s); if busy > 0 { busy -= 1 } else { a.finished(); turn() } }
    a.done(text)
    for _ in 0..<200 { a.finished(); let n = a.next(hidden: false); if case .say(let t) = n { out.append(t) } else { check(n, .end, "ends"); break } }
    return out
}
/// Today's words. Cut right behind a sentence that was already said, today's text ends it with a full stop whatever its mark was; said early it keeps its own.
func same(_ pieces: [String], _ text: String, _ name: String) {
    let got = pieces.joined(separator: " "), want = Briefing.spoken(text), more = " " + Tr.k("surface.say.more")
    if got != want, got.hasSuffix(more), want.hasSuffix("." + more), got.count == want.count, let m = got.dropLast(more.count).last, "!?。！？".contains(m) { check(String(got.dropLast(more.count + 1)), String(want.dropLast(more.count + 1)), name) }
    else { check(got, want, name) }
}

let near = "The regulator now sits next to the connector, so the hot loop is short. I moved two capacitors closer to its input pin."
let pour = "The ground pour under it is whole again. The rule check finds no errors and two warnings. Both are about the silkscreen near the mounting holes."
let code = "```sh\nkicad-cli pcb drc board.kicad_pcb\n\necho Done.\n```", table = "| Part | Now |\n|---|---|\n| C5 | 1.8 mm |"
let clock = "The clock line is 4.5 mm shorter. It no longer crosses the gap in the plane."
let steady = [near, pour, code, clock, table, "One thing is left for you. The hole at the lower left has no clearance.", near].joined(separator: "\n\n")
let answers: [(String, String, String)] = [
    ("5 s", "en", near + "\n\nBoth are routed."), ("30 s", "en", steady), ("120 s", "en", Array(repeating: steady, count: 4).joined(separator: "\n\n")),
    ("one word", "en", "yes"), ("one line", "en", "Moved `J1` two mm"), ("empty", "en", ""), ("code alone", "en", code),
    ("lists and a heading", "en", "# Result\n\nThree things:\n\n- **C5** moved\n- C6 moved\n\n1. Check the hole\n2. Order\n\nReady?\n\nThen say so!"),
    ("links and ids", "en", "See [the report](https://x.y/z).\n\nIt is at https://a.b/c too\n\nCommit 0123456789abcdef is in\n\n> a quote\n\n---\n\nDone"),
    ("a masked word", "en", "The key is •••••••• now.\n\nIt is saved.\n\nNothing else changed."),
    ("a table first", "en", table + "\n\nThat is all.\n\n" + code),
    ("Japanese", "ja", "レギュレーターをコネクターの隣に移しました。\n\n配線は短くなりましたか？\n\n" + code + "\n\nはい！問題ありません"),
    ("long Japanese", "ja", Array(repeating: "レギュレーターをコネクターの隣に移しました。配線は短くなりました。", count: 30).joined(separator: "\n\n")),
    ("Spanish", "es", "¿Listo? El plano está entero.\n\nMoví dos condensadores\n\n¡Ya está!\n\n" + code),
    ("one paragraph over the limit", "en", Array(repeating: near, count: 9).joined(separator: " ") + "\n\n" + clock),
]
for (name, lang, text) in answers {
    Tr.lang = lang
    let s = starts(text)
    for slow in 0..<4 { same(say(text, s, slow: slow), text, "\(name), voice busy for \(slow)") }
    same(say(text, s.flatMap { [$0, $0] }), text, "\(name), every state twice")
    check(say(text, []), [Briefing.spoken(text)], "\(name), a hub that sends no paragraphs")
}
Tr.lang = "en"
check(say(steady, starts(steady)).count > 3, true, "a long answer comes in pieces")
check(say(steady, starts(steady)).first, near, "the first paragraph first")

// texts of every length around the limit, from blocks in any order
let blocks = [near, pour, code, clock, table, "Ready?", "Yes!", "Two things:", "- a\n- b", "no mark at the end", "レギュレーターを移しました。", "# Head\n\nunder it", "Rev 1.8 of 2.5 mm:", "ok"]
for i in 0..<4000 {
    let text = (0..<Int.random(in: 1...14, using: &dice)).map { _ in blocks.randomElement(using: &dice)! }.joined(separator: "\n\n")
    let steps = starts(text).filter { _ in Bool.random(using: &dice) }
    same(say(text, steps, slow: Int.random(in: 0...3, using: &dice)), text, "mixed \(i)")
}

// what is given to the voice, step by step
func open(_ t: String) -> SpokenAnswer { var a = SpokenAnswer(); a.grew(t); return a }
var a = open("One.\n\nTwo.")
check(a.next(hidden: false), .say("One. Two."), "a piece")
a.grew("One.\n\nTwo.\n\nThree."); check(a.next(hidden: false), .wait, "nothing over a piece being said")
a.finished(); check(a.next(hidden: false), .say("Three."), "then the next"); a.finished()
for _ in 0..<100 { check(a.next(hidden: false), .wait, "the agent pauses: the microphone stays closed") }
a.done("One.\n\nTwo.\n\nThree."); check(a.next(hidden: false), .end, "over, and nothing said twice")
a = open("One."); _ = a.next(hidden: false); a.done("One."); check(a.next(hidden: false), .wait, "over, but the last piece is still being said"); a.finished(); check(a.next(hidden: false), .end, "and now it is not")
a = open("One."); _ = a.next(hidden: false); a.finished(); a.done("One.\n\nTwo."); check(a.next(hidden: false), .say("Two."), "the last piece"); check(a.next(hidden: false), .wait, "is said to its end"); a.finished(); check(a.next(hidden: false), .end, "before the microphone opens")
a = SpokenAnswer(); a.done("One."); _ = a.next(hidden: false); check(a.next(hidden: false), .wait, "a whole answer too")
a = open(steady); _ = a.next(hidden: false); a.finished(); check(a.next(hidden: false), .wait, "the limit is reached and the agent still writes"); a.done(steady); check(a.next(hidden: false), .end, "until it is done")

// a press, a call, the app left
a = open("One.\n\nTwo."); _ = a.next(hidden: false); a.stop(); a.finished(); check(a.next(hidden: false), .wait, "stopped while speaking")
a.grew("One.\n\nTwo.\n\nThree."); check(a.next(hidden: false), .wait, "a piece that arrives in the same moment"); a.done("One.\n\nTwo.\n\nThree."); check(a.next(hidden: false), .wait, "nor is the microphone opened by the end")
a = open("One."); a.stop(); check(a.next(hidden: false), .wait, "stopped before the first word")

// Streamer Mode
let hidden = Tr.k("surface.siri.hidden")
a = open("One."); _ = a.next(hidden: false); a.finished(); a.grew("One.\n\nTwo."); check(a.next(hidden: true), .wait, "hidden between two pieces")
check(a.next(hidden: false), .say("Two."), "shown again"); a.finished(); a.done("One.\n\nTwo.\n\nThree."); check(a.next(hidden: true), .say(hidden), "hidden at the end, as today"); a.finished(); check(a.next(hidden: true), .end, "once")
a = SpokenAnswer(); a.done("One."); check(a.next(hidden: true), .say(hidden), "hidden, a hub that sends no paragraphs")

// the hub replaced the text
a = open("One."); _ = a.next(hidden: false); a.grew("One.\n\nThe key is abcd."); a.grew("One.\n\nThe key is ••••."); a.finished(); check(a.next(hidden: false), .say("The key is ••••."), "a word masked before it was said")
a.finished(); a.grew("One.\n\nThe key is ••••.\n\nThree."); check(a.next(hidden: false), .say("Three."), "goes on behind it")
a = open("The key is abcd."); _ = a.next(hidden: false); a.finished(); a.done("The key is ••••.\n\nTwo."); check(a.next(hidden: false), .say("Two."), "a word masked after it was said: not said again")

// the connection was lost: the hub sends all that stands, or only the message
a = open("One.\n\nTwo."); _ = a.next(hidden: false); a.finished(); a.grew("One.\n\nTwo.\n\nThree.\n\nFour."); check(a.next(hidden: false), .say("Three. Four."), "what came meanwhile")
a.finished(); a.grew("One."); check(a.next(hidden: false), .wait, "a shorter text says nothing"); a.done("One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive."); check(a.next(hidden: false), .say("Five."), "the message after it")
a = open("One."); _ = a.next(hidden: false); a.finished(); a.done("Another answer.\n\nAll of it."); check(a.next(hidden: false), .say("Another answer. All of it."), "another message is said from its start")

print(failed == 0 ? "spoken answer: ok" : "spoken answer: \(failed) failed"); exit(failed == 0 ? 0 : 1)
