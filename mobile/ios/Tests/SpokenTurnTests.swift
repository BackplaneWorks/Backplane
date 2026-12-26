// A turn said while the agent works: every message once, in order, whatever looks were missed and however slow the voice is. Text only, no sound.
import Foundation

var failed = 0
func check<T: Equatable>(_ got: T, _ want: T, _ name: String) { if got != want { failed += 1; if failed < 20 { print("FAIL \(name)\n  got  \(got)\n  want \(want)") } } }
struct Dice: RandomNumberGenerator { var s: UInt64; mutating func next() -> UInt64 { s = s &* 6364136223846793005 &+ 1442695040888963407; return s ^ (s >> 29) } }
var dice = Dice(s: 41)
typealias Said = SpokenTurn.Said
func m(_ id: String, _ text: String) -> Said { Said(id: id, text: text) }
/// All the voice is given until it must wait, each piece said to its end.
func hear(_ t: inout SpokenTurn, hidden: Bool = false) -> [String] {
    var out: [String] = []
    for _ in 0..<100 { let n = t.next(hidden: hidden); if case .say(let w) = n { out.append(w); t.finished() } else { out.append(n == .end ? "<end>" : "<wait>"); break } }
    return out
}
Tr.lang = "en"

// paragraphs, a tool, another message
var t = SpokenTurn()
check(hear(&t), ["<wait>"], "nothing yet")
t.look(posted: [], rows: [m("r1", "I look at the board.")]); check(t.next(hidden: false), .say("I look at the board."), "the first paragraph")
t.look(posted: [], rows: [m("r1", "I look at the board.\n\nThen the rules.")]); check(t.next(hidden: false), .wait, "nothing over a piece being said")
t.look(posted: [m("a", "I look at the board.\n\nThen the rules.\n\nOne moment.")], rows: [m("r2", "Two errors.")])
t.finished(); check(hear(&t), ["Then the rules. One moment.", "Two errors.", "<wait>"], "the message goes on behind its row, then the next")
t.look(posted: [m("a", "I look at the board.\n\nThen the rules.\n\nOne moment.")], rows: [m("r2", "Two errors.")]); check(hear(&t), ["<wait>"], "the same look again")
t.look(posted: [m("b", "Two errors.\n\nBoth are fixed.")], rows: [], over: true); check(hear(&t), ["Both are fixed.", "<end>"], "a message that left the page is not needed again")
t.look(posted: [m("c", "Late.")], rows: []); check(hear(&t), ["<end>"], "after the end nothing is added")

// messages of one paragraph have no row
t = SpokenTurn(); t.look(posted: [m("a", "Reading."), m("b", "Fixing.")], rows: [m("r", "Done with one.")]); check(hear(&t), ["Reading.", "Fixing.", "Done with one.", "<wait>"], "posted before a row")
t = SpokenTurn(); t.look(posted: [], rows: [m("r", "Now the report.")]); t.look(posted: [m("a", "Short.")], rows: [m("r", "Now the report.")]); check(hear(&t), ["Short.", "Now the report.", "<wait>"], "and it comes before a row that still stands")

// stop, a press, another message: whatever is left is dropped
t = SpokenTurn(); t.look(posted: [m("a", "One."), m("b", "Two.")], rows: []); check(t.next(hidden: false), .say("One."), "speaking"); t.stop(); t.finished()
check(t.next(hidden: false), .wait, "stopped"); t.look(posted: [m("a", "One."), m("b", "Two."), m("c", "Three.")], rows: [], over: true); check(t.next(hidden: false), .wait, "nor is the microphone opened")

// thrown away and written again
t = SpokenTurn(); t.look(posted: [], rows: [m("r1", "The trace is 2 mm.\n\nIt is short.")]); check(hear(&t).first, "The trace is 2 mm. It is short.", "said")
t.look(posted: [], rows: []); check(hear(&t), ["<wait>"], "thrown away"); t.look(posted: [], rows: [m("r2", "The trace is 2 mm.")]); check(hear(&t), ["<wait>"], "written again the same: not said again")
t.look(posted: [m("a", "The trace is 2 mm.\n\nIt is short.\n\nGood.")], rows: [], over: true); check(hear(&t), ["Good.", "<end>"], "and goes on behind it")
t = SpokenTurn(); t.look(posted: [], rows: [m("r1", "The trace is 2 mm.")]); check(hear(&t).count, 2, "said")
t.look(posted: [], rows: [m("r2", "The trace is 3 mm.")]); check(hear(&t), ["The trace is 3 mm.", "<wait>"], "written anew: from its start")
t = SpokenTurn(); t.look(posted: [], rows: [m("r1", "Unsaid."), m("r2", "Kept.")]); t.look(posted: [m("b", "Kept.\n\nAll.")], rows: []); check(hear(&t), ["Kept. All.", "<wait>"], "an older reply that will have no message")
t = SpokenTurn(); t.look(posted: [m("a", "One.")], rows: [m("r", "Half.")]); t.look(posted: [m("a", "One.")], rows: [], over: true); check(hear(&t), ["One.", "<end>"], "the turn ended without the rest")
t = SpokenTurn(); t.look(posted: [], rows: [m("r", "The key is abcd.")]); t.look(posted: [], rows: [m("r", "The key is ••••.")]); check(hear(&t).first, "The key is ••••.", "a word masked before it was said")

// what has nothing to say
let table = "| a | b |\n|---|---|\n| 1 | 2 |"
// a reply cut off by the message: its last words come late, as a row that will have no message
t = SpokenTurn(); t.look(posted: [], rows: [m("r1", "|---|---|"), m("r2", "I look at it.")]); check(hear(&t), ["<wait>"], "its message may be on its way")
t.look(posted: [], rows: [m("r1", "|---|---|"), m("r2", "I look at it.")]); check(hear(&t), ["I look at it.", "<wait>"], "but is not waited for")
t.look(posted: [m("b", "I look at it.\n\nGood.")], rows: [], over: true); check(hear(&t), ["Good.", "<end>"], "and holds up nothing after")
t = SpokenTurn(); t.look(posted: [], rows: [m("r1", "First."), m("r2", "Second.")]); check(t.next(hidden: false), .say("First."), "one reply"); t.finished()
t.look(posted: [m("a", "First.\n\nIts end.")], rows: [m("r2", "Second.")]); check(hear(&t), ["Its end.", "Second.", "<wait>"], "its message comes a look later: still in order")
t = SpokenTurn(); t.look(posted: [m("a", "One."), m("b", table)], rows: [], over: true); check(hear(&t), ["One.", "<end>"], "a table alone is passed over")
t = SpokenTurn(); t.look(posted: [m("b", table)], rows: [], over: true); check(hear(&t), ["", "<end>"], "nothing at all to say: the voice says Done, as before")
t = SpokenTurn(); t.look(posted: [m("b", "```sh\nls\n```\n\nSee [it](https://x.y/z), https://a.b/c.")], rows: [], over: true); check(hear(&t), [Briefing.spoken("```sh\nls\n```\n\nSee [it](https://x.y/z), https://a.b/c."), "<end>"], "code and links as before")

// a hub that sends no paragraphs: the last message, once the turn is over
t = SpokenTurn(); t.look(posted: [m("a", "Reading.")], rows: nil); check(hear(&t), ["<wait>"], "older hub: waits"); check(t.shown, "Reading.", "and shows it")
t.look(posted: [m("a", "Reading."), m("b", "Answer.\n\nAll.")], rows: nil); t.look(posted: [m("a", "Reading."), m("b", "Answer.\n\nAll.")], rows: nil, over: true); check(hear(&t), ["Answer. All.", "<end>"], "older hub: the last message alone")

// Streamer Mode
let veil = Tr.k("surface.siri.hidden")
t = SpokenTurn(); t.look(posted: [m("a", "One.")], rows: []); _ = hear(&t); t.look(posted: [m("a", "One."), m("b", "Two."), m("c", "Three.")], rows: []); check(hear(&t, hidden: true), ["<wait>"], "hidden while it works")
check(t.next(hidden: false), .say("Two."), "shown again"); t.finished(); t.look(posted: [], rows: [], over: true); check(hear(&t, hidden: true), [veil, "<end>"], "hidden at the end: said once")
t = SpokenTurn(); t.look(posted: [m("a", "One."), m("b", "Two.")], rows: [], over: true); check(hear(&t, hidden: true), [veil, "<end>"], "once, however many messages")
t = SpokenTurn(); t.look(posted: [m("a", "One.")], rows: [], over: true); _ = t.next(hidden: false); t.finished(); check(hear(&t, hidden: true), ["<end>"], "all was said before")

// a turn as the hub shows it, looked at now and then
let blocks = ["I look at it.", "The pour is whole again. The rule check finds no errors.", "Ready?", "Three things:", "- a\n- b", "```sh\nls\n\nls\n```", table, "no mark at the end", "レギュレーターを移しました。", "# Head\n\nunder it", Array(repeating: "A long line of words that goes on.", count: 12).joined(separator: " ")]
/// The rows the hub shows for the first `n` paragraphs, none for the first of a message alone.
func cut(_ bs: [String], _ n: Int) -> String { bs[..<n].joined(separator: "\n\n") }
let more = " " + Tr.k("surface.say.more")
for run in 0..<6000 {
    let turn = (0..<Int.random(in: 1...8, using: &dice)).map { i in (0..<Int.random(in: 1...7, using: &dice)).map { _ in blocks.randomElement(using: &dice)! } + (Bool.random(using: &dice) ? ["Number \(i)."] : []) }
    let whole = turn.map { $0.joined(separator: "\n\n") }
    var s = SpokenTurn(), got: [String] = [], busy = 0, row = 0
    let slow = Int.random(in: 0...6, using: &dice), seen = Double.random(in: 0.1...1, using: &dice), page = Int.random(in: 1...8, using: &dice)
    func voice() { if busy > 0 { busy -= 1; if busy == 0 { s.finished() } }; if busy == 0, case .say(let w) = s.next(hidden: false) { got.append(w); busy = slow + 1 } }
    var known = -1 // the newest message the last look held: a look reaches back to it
    func look(_ done: Int, _ live: [Said], over: Bool = false) {
        guard over || Double.random(in: 0..<1, using: &dice) < seen else { voice(); return }
        let from = max(0, min(known, done - page))
        s.look(posted: (from..<max(from, done)).map { m("m\($0)", whole[$0]) }, rows: live, over: over); known = done - 1; voice()
    }
    for (i, bs) in turn.enumerated() {
        row += 1
        if bs.count > 1, Int.random(in: 0..<6, using: &dice) == 0 { look(i, [m("r\(row)", cut(bs, 1))]); look(i, []); row += 1 } // begun, thrown away, begun again (a message of one paragraph never has a row)
        for n in 1..<max(1, bs.count) { look(i, [m("r\(row)", cut(bs, n))]) }
        look(i + 1, [])
    }
    look(turn.count, [], over: true)
    var ended = false
    for _ in 0..<400 { if busy > 0 { s.finished(); busy = 0 }; let n = s.next(hidden: false); if case .say(let w) = n { got.append(w); busy = 1 } else if n == .end { ended = true; break } }
    check(ended, true, "ends \(run)")
    let want = whole.map { Briefing.spoken($0) }.filter { !$0.isEmpty }.joined(separator: " ")
    // the one known difference: a sentence said early keeps its own mark before "The rest is in the thread."
    func plain(_ x: String) -> String { ["?", "!", "。"].reduce(x) { $0.replacingOccurrences(of: $1 + more, with: "." + more) } }
    check(plain(got.filter { !$0.isEmpty }.joined(separator: " ")), plain(want), "turn \(run)")
}
print(failed == 0 ? "spoken turn: ok" : "spoken turn: \(failed) failed"); exit(failed == 0 ? 0 : 1)
