import Foundation

// swiftc ReviewModel.swift main.swift (scripts/mobile/ios-unit-tests.sh): the Diff page's model, the hub's `viewer.review` page decoded and the
// layout functions every client shares (the cases of web/test/diff-model.test.ts; the desktop twin: native/gpui/src/screens/diffview.rs)
var failed = 0
func check(_ ok: Bool, _ what: String) { if !ok { failed += 1; print("FAIL", what) } }
typealias R = ReviewModel

func head(_ h: String, _ a: [String] = ["stage", "discard"]) -> R.Row { R.Row(k: 4, t: "@@ -1,4 +1,5 @@ fn main() {", h: h, a: a) }
func ctx(_ o: Int, _ n: Int, _ i: Int) -> R.Row { R.Row(k: 0, t: "c\(o)", o: String(o), n: String(n), i: i) }
func del(_ o: Int, _ i: Int) -> R.Row { R.Row(k: 2, t: "d\(o)", o: String(o), i: i) }
func add(_ n: Int, _ i: Int) -> R.Row { R.Row(k: 1, t: "a\(n)", n: String(n), i: i) }
func run(_ n: Int, _ from: Int = 1) -> [R.Row] { (0..<n).map { ctx(from + $0, from + $0, $0) } }
let LINES: [R.Row] = [head("h1"), ctx(1, 1, 0), del(2, 1), del(3, 2), add(2, 3), ctx(4, 3, 4), head("h2", ["unstage"]), ctx(20, 19, 0), add(20, 1), add(21, 2),
                      R.Row(k: 3, t: "\\ No newline at end of file", i: 3)]

let picked = R.Pick(file: "a", a: 1, b: 1)
let originalRows = [R.File(name: "a", lines: [head("one"), add(10, 0)])]
check(picked.survives(originalRows, originalRows), "same rows keep selection")
check(!picked.survives(originalRows, [R.File(name: "a", lines: [head("two"), add(20, 0)])]), "same row index in a new hunk")
check(!picked.survives(originalRows, []), "file removed")
// two columns from the hub's rows: context on both sides, a removal beside the addition that replaced it, the rest alone
do {
    let s = R.splitRows(LINES)
    let drawn = s.map { r in r.full.map { "=\($0.k)" } ?? "\(r.left?.t ?? "·")|\(r.right?.t ?? "·")" }
    check(drawn == ["=4", "c1|c1", "d2|a2", "d3|·", "c4|c4", "=4", "c20|c20", "·|a20", "·|a21", "=3"], "split rows \(drawn)")
    check(s[2].li == 2 && s[2].ri == 4 && s[3].ri == -1 && s[7].li == -1, "split indices")
    check(R.splitRows([]).isEmpty, "no rows, no split rows")
    // a note between the removals and the additions stays after the pair it belongs to
    let noted = [head("h"), del(1, 0), R.Row(k: 3, t: "\\ No newline at end of file", i: 1), add(1, 2)]
    check(R.splitRows(noted).map { $0.full?.k ?? -1 } == [4, -1, 3], "a note after its pair")
}

// unchanged stretches: a long run keeps three lines at each end, none at a header or the file's end, and never hides a comment
do {
    let lines = [head("h")] + run(20) + [add(21, 20)] + run(20, 22)
    check(R.foldContext(lines) == [R.Fold(from: 1, to: 17), R.Fold(from: 25, to: 41)], "folds at a header and the file's end \(R.foldContext(lines))")
    let mid = [head("h"), add(1, 0)] + run(20, 2) + [add(22, 21)]
    check(R.foldContext(mid) == [R.Fold(from: 5, to: 18)], "a fold between two changes \(R.foldContext(mid))")
    check(R.foldContext([head("h"), add(1, 0)] + run(9, 2) + [add(11, 10)]).isEmpty, "a short run stays")
    var noted = mid
    noted[11].c = ["k1"]
    check(R.foldContext(noted) == [R.Fold(from: 5, to: 10), R.Fold(from: 12, to: 18)], "a commented row is never put away \(R.foldContext(noted))")
    check(R.foldContext([]).isEmpty && R.foldContext([head("h")]).isEmpty, "nothing to fold")
    check(R.Fold(from: 5, to: 18).count == 14, "a fold's count")

    // what a file draws: the stretch as one item until it is opened, in one column and in two
    let u = R.unifiedItems(mid)
    check(u.count == mid.count - 14 + 1 && u[5] == .fold(R.Fold(from: 5, to: 18)) && u[4] == .row(4) && u[6] == .row(19), "unified items \(u.count)")
    check(R.unifiedItems(mid, opened: [5]) == (0..<mid.count).map { R.Item.row($0) }, "an opened stretch shows its rows")
    let sp = R.splitItems(mid)
    check(sp.count == u.count && sp[5] == .fold(R.Fold(from: 5, to: 18)), "split items \(sp.count)")
    if case .pair(let p) = sp[6] { check(p.li == 19 && p.ri == 19, "the row after the fold") } else { check(false, "a pair after the fold") }
    check(R.splitItems(mid, opened: [5]).count == R.splitRows(mid).count, "an opened stretch in two columns")
}

// what a selection names
do {
    check(R.commentAnchor(LINES, 4, 1) == R.Anchor(side: "new", l0: 1, l1: 2), "a comment's lines are the new side's")
    check(R.commentAnchor(LINES, 2, 3) == R.Anchor(side: "old", l0: 2, l1: 3), "the old side's for removed lines only")
    check(R.commentAnchor(LINES, 8, 9) == R.Anchor(side: "new", l0: 20, l1: 21), "added lines")
    check(R.commentAnchor(LINES, 0, 0) == nil, "a header is no line")
    check(R.commentAnchor(LINES, 10, 10) == nil, "a note is no line")
    check(R.commentAnchor(LINES, 40, 50) == nil && R.commentAnchor([], 0, 0) == nil, "rows that are not there")

    check(R.lineTarget(LINES, 1, 4) == R.Target(hunk: "h1", acts: ["stage", "discard"], lines: [1, 2, 3]), "staging lines names the hunk and the changed lines")
    check(R.lineTarget(LINES, 9, 9) == R.Target(hunk: "h2", acts: ["unstage"], lines: [2]), "one line of the second hunk")
    check(R.lineTarget(LINES, 5, 5) == nil, "context holds no change")
    check(R.lineTarget(LINES, 4, 8) == nil, "one patch is one hunk")
    check(R.hunkOf(LINES, 9) == 6 && R.hunkOf(LINES, 0) == 0 && R.hunkOf([ctx(1, 1, 0)], 0) == -1, "the hunk a row belongs to")

    // tapping line numbers: one line, then the lines between; the same line lets go; a range starts again; a header is no line
    let one = R.tap(nil, file: "a.rs", row: 2, lines: LINES)
    check(one == R.Pick(file: "a.rs", a: 2, b: 2), "a tap picks the line")
    let range = R.tap(one, file: "a.rs", row: 4, lines: LINES)
    check(range == R.Pick(file: "a.rs", a: 2, b: 4) && range?.lo == 2 && range?.hi == 4, "another tap picks the lines between")
    let up = R.tap(R.Pick(file: "a.rs", a: 4, b: 4), file: "a.rs", row: 1, lines: LINES)
    check(up?.lo == 1 && up?.hi == 4 && (up?.holds("a.rs", 3) ?? false) && !(up?.holds("b.rs", 3) ?? true) && !(up?.holds("a.rs", 5) ?? true), "a range upwards")
    check(R.tap(one, file: "a.rs", row: 2, lines: LINES) == nil, "the picked line again lets it go")
    check(R.tap(range, file: "a.rs", row: 8, lines: LINES) == R.Pick(file: "a.rs", a: 8, b: 8), "a tap after a range starts again")
    check(R.tap(one, file: "b.rs", row: 1, lines: LINES) == R.Pick(file: "b.rs", a: 1, b: 1), "another file starts again")
    check(R.tap(one, file: "a.rs", row: 0, lines: LINES) == one && R.tap(one, file: "a.rs", row: 10, lines: LINES) == one && R.tap(nil, file: "a.rs", row: 99, lines: LINES) == nil, "a header, a note, no row: no pick")
    // one line up or down: a single line moves, of a range the end picked last; headers and notes are passed over
    check(one.flatMap { R.nudge($0, by: 1, lines: LINES) } == R.Pick(file: "a.rs", a: 3, b: 3), "one line down")
    check(one.flatMap { R.nudge($0, by: -1, lines: LINES) } == R.Pick(file: "a.rs", a: 1, b: 1), "one line up")
    check(range.flatMap { R.nudge($0, by: -1, lines: LINES) } == R.Pick(file: "a.rs", a: 2, b: 3), "a range's last end moves")
    check(R.nudge(R.Pick(file: "a.rs", a: 7, b: 7), by: -1, lines: LINES) == R.Pick(file: "a.rs", a: 5, b: 5), "past a header")
    check(R.nudge(R.Pick(file: "a.rs", a: 1, b: 1), by: -1, lines: LINES) == nil && R.nudge(R.Pick(file: "a.rs", a: 9, b: 9), by: 1, lines: LINES) == nil, "no line above the first or below the last")
    let long = [head("h"), add(1, 0)] + run(20, 2) + [add(22, 21)]
    if let away = R.foldContext(long).first {
        let above = R.Pick(file: "a.rs", a: away.from - 1, b: away.from - 1)
        check(R.nudge(above, by: 1, lines: long)?.b == away.to + 1, "past the lines put away")
        check(R.nudge(above, by: 1, lines: long, opened: [away.from])?.b == away.from, "into them once they are opened")
    } else { check(false, "the long run has lines put away") }
    check(R.place("src/a.rs", R.Anchor(side: "new", l0: 12, l1: 14)) == "src/a.rs:12-14", "a place")
    check(R.place("src/a.rs", R.Anchor(side: "old", l0: 7, l1: 7)) == "src/a.rs:7 (old)", "a place on the old side")
}

// words and places
do {
    func comment(_ id: String, _ file: String, _ state: String, _ placed: Bool) -> R.Comment { R.Comment(id: id, file: file, l0: 1, l1: 1, place: file + ":1", text: "x", by: "person", state: state, placed: placed) }
    let page = R.Page(files: [R.File(name: "a.rs", lines: LINES), R.File(name: "b.rs", lines: [head("h3")])],
                      comments: [comment("k1", "a.rs", "held", true), comment("k2", "a.rs", "open", false), comment("k3", "gone.rs", "open", false)])
    check(R.hunkStops(page.files) == [[0, 0], [0, 6], [1, 0]], "the stops of next and previous change")
    let h = R.headerParts("@@ -1,4 +1,5 @@ fn main() {")
    check(h.range == "@@ -1,4 +1,5 @@" && h.context == "fn main() {", "a header's parts \(h)")
    let bare = R.headerParts("@@ -1 +1 @@")
    check(bare.range == "@@ -1 +1 @@" && bare.context == "", "a header without context \(bare)")
    let odd = R.headerParts("\\ Too big to show here")
    check(odd.range == "\\ Too big to show here" && odd.context == "", "not a header: the whole text")
    check(R.headerParts("@@ @@").range == "@@ @@" && R.headerParts("@@ -1 +1 @@ a @@ b").context == "a @@ b" && R.headerParts("").range == "", "odd headers")
    check(R.statusBadge("added") == ("A", "add") && R.statusBadge("deleted") == ("D", "del") && R.statusBadge("renamed").letter == "R" && R.statusBadge("copied").letter == "C" && R.statusBadge("x") == ("M", "mod"), "a status letter")

    // one word for the one that loses work, in every scope
    check(R.actLabel("discard", "thread") == "Discard" && R.actLabel("discard", "unstaged", "lines") == "Discard lines" && R.actLabel("discard", "thread", "lines") == "Discard lines", "discard, never revert")
    check(R.actLabel("stage", "unstaged", "file") == "Stage file" && R.actLabel("unstage", "staged") == "Unstage" && R.actLabel("discard", "thread", "file") == "Discard file" && R.actLabel("odd", "thread") == "odd", "the buttons' words")

    // comments whose lines left the diff are listed with their file, or above the page
    check(R.unplaced(page, "a.rs").map { $0.id } == ["k2"], "outdated comments of a file")
    check(R.unplaced(page, nil).map { $0.id } == ["k3"], "comments of files that left the diff")

    // two columns need the room
    check(R.effectiveMode("split", 1200) == "split" && R.effectiveMode("split", 720) == "split" && R.effectiveMode("split", 500) == "unified" && R.effectiveMode("unified", 1200) == "unified", "two columns need the room")
    check(R.contexts == [3, 10, 25, 100000] && R.wholeFile(100000) && !R.wholeFile(25), "the contexts on offer")
}

// the hub's page as it sends it (docs/PHONE-DATA.md `viewer.review`): a header with h/a/st, rows with g, s, c, comments in all three states
let json = #"""
{"review": {"summary": "2 files, +3 −1", "scope": "thread", "context": 3, "held": 1, "open": 1, "undo": "src/main.rs", "more": 2, "rev": 2,
  "scopes": [{"id": "thread", "label": "Thread", "n": null}, {"id": "unstaged", "label": "Unstaged", "n": 2}, {"id": "staged", "label": "Staged", "n": 1}],
  "files": [
    {"name": "src/main.rs", "from": "", "status": "modified", "add": 2, "del": 1, "binary": false, "acts": ["stage", "discard"], "st": "some", "lines": [
      {"k": 4, "t": "@@ -10,4 +10,5 @@ fn main() {", "o": "", "n": "", "h": "ab12cd", "a": ["stage", "discard"], "st": "some"},
      {"k": 0, "t": "    let a = 1;", "o": "10", "n": "10", "i": 0, "g": [[0, "    "], [1, "let"], [0, " a = "], [4, "1"], [0, ";"]]},
      {"k": 2, "t": "    let b = \"old\";", "o": "11", "n": "", "i": 1, "g": [[0, "    "], [1, "let"], [0, " b = "], [10, "\"old\""], [0, ";"]]},
      {"k": 1, "t": "    let b = \"new\";", "o": "", "n": "11", "i": 2, "s": true, "c": ["c1", "c2"], "g": [[0, "    "], [1, "let"], [0, " b = "], [10, "\"new\""], [0, ";"]]},
      {"k": 1, "t": "    // done", "o": "", "n": "12", "i": 3, "g": [[0, "    "], [3, "// done"]]},
      {"k": 3, "t": "\\ No newline at end of file", "o": "", "n": "", "i": 4}
    ]},
    {"name": "assets/logo.png", "from": "assets/old.png", "status": "renamed", "add": 0, "del": 0, "binary": true, "big": true, "acts": [], "lines": [], "later": 1}
  ],
  "comments": [
    {"id": "c1", "file": "src/main.rs", "side": "new", "l0": 11, "l1": 11, "place": "src/main.rs:11", "text": "Why **new**?", "by": "person", "at": 1765000000, "state": "held", "placed": true, "hunk": "ab12cd", "snip": "", "replies": []},
    {"id": "c2", "file": "src/main.rs", "side": "new", "l0": 10, "l1": 11, "place": "src/main.rs:10-11", "text": "Keep `a`.", "by": "person", "at": 1765000100, "state": "open", "placed": true, "hunk": "ab12cd", "snip": "",
      "replies": [{"id": "r1", "text": "Kept.", "by": "agent", "at": 1765000200}]},
    {"id": "c3", "file": "src/gone.rs", "side": "old", "l0": 3, "l1": 4, "place": "src/gone.rs:3-4 (old)", "text": "Fixed.", "by": "person", "at": 1765000300, "state": "resolved", "placed": false, "hunk": "", "snip": "-old line\n+new line", "replies": []}
  ]},
 "text": "staged 1 hunk"}
"""#
do {
    let a = try JSONDecoder().decode(R.Answer.self, from: Data(json.utf8))
    check(a.text == "staged 1 hunk", "the answer's words")
    if let p = a.review {
        check(p.summary == "2 files, +3 −1" && p.scope == "thread" && p.context == 3 && p.held == 1 && p.open == 1 && p.undo == "src/main.rs" && p.more == 2, "the page's own fields")
        check(p.scopes.map { $0.id } == ["thread", "unstaged", "staged"] && p.scopes[0].n == nil && p.scopes[1].n == 2 && p.scopes[2].label == "Staged", "scopes \(p.scopes)")
        check(p.files.count == 2, "two files")
        if p.files.count == 2 {
            let f = p.files[0], b = p.files[1]
            check(f.name == "src/main.rs" && f.status == "modified" && f.add == 2 && f.del == 1 && !f.binary && !f.big && f.acts == ["stage", "discard"] && f.st == "some" && f.lines.count == 6, "a file")
            check(b.from == "assets/old.png" && b.status == "renamed" && b.binary && b.big && b.acts.isEmpty && b.st == "" && b.lines.isEmpty, "a binary file")
            if f.lines.count == 6 {
                let h = f.lines[0]
                check(h.k == 4 && h.h == "ab12cd" && h.a == ["stage", "discard"] && h.st == "some" && h.i == nil && h.g.isEmpty, "a header row")
                let c = f.lines[1]
                check(c.k == 0 && c.o == "10" && c.n == "10" && c.i == 0 && c.g == [R.Run(0, "    "), R.Run(1, "let"), R.Run(0, " a = "), R.Run(4, "1"), R.Run(0, ";")], "runs \(c.g)")
                check(c.g.map { $0.text }.joined() == c.t && !c.s && c.c.isEmpty, "the runs join to the line")
                let d = f.lines[2]
                check(d.k == 2 && d.n == "" && d.g[3].kind == 2 && d.g[3].changed && !d.g[1].changed && d.g[1].kind == 1, "a changed word")
                let n = f.lines[3]
                check(n.k == 1 && n.s && n.c == ["c1", "c2"] && n.i == 2, "a staged, commented row")
                check(f.lines[5].k == 3 && f.lines[5].g.isEmpty, "a note")
                check(R.lineTarget(f.lines, 2, 3) == R.Target(hunk: "ab12cd", acts: ["stage", "discard"], lines: [1, 2]), "the decoded rows name a target")
                check(R.commentAnchor(f.lines, 1, 3) == R.Anchor(side: "new", l0: 10, l1: 11), "and an anchor")
            }
        }
        check(p.comments.map { $0.state } == ["held", "open", "resolved"], "comments in all three states")
        if p.comments.count == 3 {
            let h = p.comments[0], o = p.comments[1], r = p.comments[2]
            check(h.id == "c1" && h.file == "src/main.rs" && h.side == "new" && h.l0 == 11 && h.l1 == 11 && h.place == "src/main.rs:11" && h.text == "Why **new**?" && h.by == "person" && h.at == 1765000000 && h.placed && h.hunk == "ab12cd", "a held comment")
            check(o.replies.count == 1 && o.replies[0].id == "r1" && o.replies[0].text == "Kept." && o.replies[0].by == "agent" && o.replies[0].at == 1765000200, "a reply")
            check(!r.placed && r.side == "old" && r.snip == "-old line\n+new line" && r.l0 == 3 && r.l1 == 4, "a resolved comment whose lines left")
        }
        check(R.unplaced(p, nil).map { $0.id } == ["c3"] && R.unplaced(p, "src/main.rs").isEmpty, "the decoded page's stray comments")
    } else { check(false, "the page decodes") }

    // forgiving: an empty page, a page without a review, an odd run
    let empty = try JSONDecoder().decode(R.Answer.self, from: Data(#"{"review": {}}"#.utf8))
    check(empty.review == R.Page(scope: "", context: 3), "an empty page \(String(describing: empty.review))")
    let none = try JSONDecoder().decode(R.Answer.self, from: Data(#"{"text": "done"}"#.utf8))
    check(none.review == nil && none.text == "done", "an answer without a page")
    let odd = try JSONDecoder().decode(R.Row.self, from: Data(#"{"k": 1.0, "t": "x", "g": [[1, "x", "more"]], "i": null}"#.utf8))
    check(odd.k == 1 && odd.g == [R.Run(1, "x")] && odd.i == nil, "an odd row \(odd)")
    let bad = try JSONDecoder().decode(R.Row.self, from: Data(#"{"k": 1, "t": "x", "g": [["x"]]}"#.utf8))
    check(bad.g.isEmpty && bad.t == "x", "runs that are not pairs: plain")
    let code = try JSONDecoder().decode(R.CodeAnswer.self, from: Data(#"{"id": "c9", "sent": ["c1", "c2"]}"#.utf8))
    check(code.id == "c9" && code.sent == ["c1", "c2"], "review.code's answer")
    check((try JSONDecoder().decode(R.CodeAnswer.self, from: Data("{}".utf8))).sent.isEmpty, "an empty answer")
} catch { check(false, "decoding threw \(error)") }

var commentSave = R.CommentSave()
check(commentSave.begin(), "start comment")
check(!commentSave.begin(), "double tap while saving")
check(!commentSave.finish(error: "offline") && commentSave.refusal == "offline", "keep refused draft open")
check(commentSave.begin() && commentSave.refusal == nil, "explicit retry")
check(commentSave.finish(error: nil), "accepted comment dismisses")
if failed > 0 { print("\(failed) failed"); exit(1) }
print("review model ok")
