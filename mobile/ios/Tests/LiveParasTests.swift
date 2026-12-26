import Foundation

var failed = 0
func check(_ got: [String], _ want: [String], _ name: String) { if got != want { failed += 1; print("FAIL \(name): got \(got), want \(want)") } }
func paras(_ f: [String: Any], sub: Int = 7, thread: String = "t1") -> [String: Any] { ["t": "d", "k": "paras", "sub": sub, "thread": thread].merging(f) { _, b in b } }
func entry(_ still: [String], sub: Int = 7) -> [String: Any] { ["k": "entry", "sub": sub, "thread": "t1", "entry": ["id": "m9"], "paras": still] }
func texts(_ p: LiveParas) -> [String] { p.rows.map { $0.id + ":" + $0.pieces.joined(separator: "|") } }
func row(_ id: String, _ t: String) -> LivePara { LivePara(id: id, pieces: [t]) }
func open(_ rows: LivePara...) -> LiveParas { var p = LiveParas(); let a = p.ask("t1"); p.answer(a, sub: 7, rows: rows); return p }

// a reply grows piece by piece and goes with its message
var p = open()
p.push(paras(["id": "a", "text": "One.", "ids": ["a"]])); p.push(paras(["id": "a", "append": "Two."]))
check(texts(p), ["a:One.|Two."], "grows")
p.push(entry([])); check(texts(p), [], "goes with its message")

// rows and text of one push are one change; no rows at all
p = open(row("a", "One.")); p.push(paras(["id": "b", "text": "Next.", "ids": ["b"]])); check(texts(p), ["b:Next."], "ids and text")
p.push(paras(["ids": [String]()])); check(texts(p), [], "ids empty")

// a message keeps the rows it names; one without the word keeps all
p = open(row("a", "One."), row("b", "Two."))
p.push(["k": "entry", "sub": 7, "thread": "t1", "id": "a"]); check(texts(p), ["a:One.", "b:Two."], "an entry without the word")
p.push(entry(["b"])); check(texts(p), ["b:Two."], "an entry with it")

// an append whose start never came shows nothing
p = open(); p.push(paras(["id": "a", "append": "the second half"])); check(texts(p), [], "a missed start")

// a push handled before its answer is not lost, and one of the old subscription is not added twice
p = open(row("a", "One.")); var ask = p.ask("t1")
p.push(paras(["id": "a", "append": "Two."])); check(texts(p), ["a:One.|Two."], "the old subscription until the answer")
p.push(paras(["id": "a", "append": "Three."], sub: 8)); p.answer(ask, sub: 8, rows: [row("a", "One.Two.")])
check(texts(p), ["a:One.Two.|Three."], "an early push")
p.push(paras(["id": "a", "append": "Three."], sub: 7)); check(texts(p), ["a:One.Two.|Three."], "the old subscription after it")

// only the newest ask counts, and a failed one leaves nothing waiting
p = LiveParas(); let old = p.ask("t1"), new = p.ask("t1")
p.answer(old, sub: 7, rows: [row("a", "One.")]); check(texts(p), [], "an older ask")
p.answer(new, sub: 8, rows: [row("a", "One.Two.")]); check(texts(p), ["a:One.Two."], "the newest ask")
ask = p.ask("t1"); p.failed(ask); p.answer(ask, sub: 9, rows: []); check(texts(p), ["a:One.Two."], "a failed ask")

// leaving the thread or losing the socket drops everything, and what is still on its way
p = open(row("a", "One.")); p.leave("t2"); check(texts(p), ["a:One."], "another thread left")
ask = p.ask("t1"); p.leave("t1"); p.answer(ask, sub: 9, rows: [row("a", "One.")]); p.push(paras(["id": "a", "text": "One."])); check(texts(p), [], "left")
p = open(row("a", "One.")); p.clear(); p.push(paras(["id": "a", "text": "One."])); check(texts(p), [], "the socket gone")
p = open(row("a", "One.")); _ = p.ask("t2"); check(texts(p), [], "another thread opened")
p = open(row("a", "One.")); p.push(paras(["id": "a", "append": "Two."], thread: "t2")); check(texts(p), ["a:One."], "another thread's push")

print(failed == 0 ? "live paragraphs: ok" : "live paragraphs: \(failed) failed"); exit(failed == 0 ? 0 : 1)
