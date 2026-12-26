import Foundation

// swiftc PictureTries.swift main.swift (scripts/mobile/ios-unit-tests.sh): how often a row asks for a picture
var wrong = 0
func check(_ ok: Bool, _ what: String) { if !ok { wrong += 1; print("FAIL", what) } }

/// The row as SwiftUI runs it: `task(id:)` starts again when the key changed, and only then.
struct Row {
    var tries = DPictureTries(); var ran: DPictureTries.Key?; var asked = 0
    mutating func draw(_ id: String?, _ connection: Int, answer: Bool, connectionAtEnd: Int? = nil) {
        var now = connection
        for _ in 0..<20 {
            let key = tries.key(id, now)
            if key == ran { return }
            ran = key
            guard tries.due(id, now) else { continue }
            if let id { asked += 1; tries.ended(id, on: now, ok: answer) } else { tries.away() }
            now = connectionAtEnd ?? now
        }
        check(false, "the row never comes to rest")
    }
}

var a = Row()
a.draw("p", 1, answer: false); check(a.asked == 1, "asked when drawn")
a.draw("p", 1, answer: false); check(a.asked == 1, "a lasting refusal is not asked again on the same connection")
a.draw("p", 2, answer: false); check(a.asked == 2, "asked once on the next connection")
a.draw("p", 2, answer: true); check(a.asked == 2, "and not again there")
a.draw("p", 3, answer: true); check(a.asked == 3, "until it is there")
a.draw("p", 3, answer: true); a.draw("p", 4, answer: true); check(a.asked == 3, "what is there is not asked for again")
a.draw(nil, 4, answer: true); a.draw("p", 4, answer: true); check(a.asked == 4, "a row that went away asks when it is drawn again")

var b = Row()
b.draw("p", 1, answer: false, connectionAtEnd: 2); check(b.asked == 2, "failed after the connection had changed: asked on the new one")
b.draw(nil, 2, answer: true); b.draw("p", 2, answer: false); check(b.asked == 3, "refused, away and back: once more")

var c = Row()
c.draw("p", 1, answer: true); c.draw("q", 1, answer: false); c.draw("q", 2, answer: true); check(c.asked == 3, "another picture in the same place")

var e = DPictureTries()
e.ended("p", on: 1, ok: true); e.away()
check(e.due("p", 1), "away and back at once: the picture was let go of, so it is asked for again")
e.ended("p", on: 1, ok: true, cancelled: true); check(e.due("p", 1), "a picture whose run was cancelled is not there")
e.ended("p", on: 1, ok: true); check(!e.due("p", 1), "and there once a run ended")

var d = DPictureTries()
let first = d.key("p", 1)
check(d.key("p", 2) == first, "a download under way is left alone when the connection changes")
d.ended("p", on: 1, ok: false); check(d.key("p", 2) != first && d.due("p", 2) && !d.due("p", 1), "after a failure it follows the connection")

// a thread opened without a network: the row is away, comes near, fails; whatever the run of the row away does after that is not heard
var f = DPictureTries(); f.away(); let near = f.key("p", 1)
f.ended("p", on: 1, ok: false); check(f.key("p", 1) != near && f.due("p", 2), "it failed, so it follows the connection")

// a row of 160 points, by where the screen's part of 600 points lies from the row's top
func seen(_ y: CGFloat) -> DNearby { DNearby(viewport: CGRect(x: 0, y: y, width: 400, height: 600), row: CGSize(width: 400, height: 160)) }
check(seen(-400).near && seen(-1100).near && seen(700).near, "on the screen, and a screen above or below it")
check(!seen(-1300).near && !seen(900).near, "not further away")
check(seen(-400) != seen(-399), "a near row tells of each move: a change that was lost is made good by the next")
check(seen(-1300) == seen(-2000) && seen(-1300) == seen(900), "a far row does not")
check(DNearby(viewport: nil, row: .zero).near, "a row in no list is near")

print(wrong == 0 ? "ok" : "\(wrong) failed"); exit(wrong == 0 ? 0 : 1)
