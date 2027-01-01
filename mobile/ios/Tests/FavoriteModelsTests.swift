import CoreGraphics
import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
typealias O = [String: Any]
let cases = try! JSONSerialization.jsonObject(with: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))) as! O
func nums(_ v: Any?) -> [CGFloat] { (v as! [NSNumber]).map { CGFloat($0.doubleValue) } }
func rect(_ v: Any?) -> CGRect { let n = nums(v); return CGRect(x: n[0], y: n[1], width: n[2], height: n[3]) }

for c in cases["rows"] as! [O] {
    let name = c["name"] as! String
    let favorites = try! JSONDecoder().decode([DFavorite].self, from: JSONSerialization.data(withJSONObject: c["favorites"]!))
    let got = FavoriteRow.list(favorites, provider: c["provider"] as! String, model: c["model"] as! String)
    let want = c["want"] as! [[Any]]
    check(got.count == want.count, name, got)
    for (g, w) in zip(got, want) { check(g.name == w[0] as! String && g.sub == w[1] as! String && g.on == w[2] as! Bool && g.ok == w[3] as! Bool, name, g) }
}
for c in cases["places"] as! [O] {
    let want = c["want"] as! O, box = rect(c["box"])
    let got = FavoritePlace(box: box, anchor: rect(c["anchor"]), rows: c["rows"] as! Int, row: nums([c["row"]!])[0])
    check(got.frame == rect(want["frame"]) && got.above == want["above"] as! Bool && got.scroll == nums([want["scroll"]!])[0], c["name"] as! String, got)
    check(box.contains(got.frame) && !got.frame.intersects(rect(c["anchor"])), "on the screen, clear of the chip: \(c["name"]!)", got)
}
for c in cases["touches"] as! [O] {
    let name = c["name"] as! String, ok = c["ok"] as? [Bool]
    let lines: FavoriteTouch.Lines = ok.map { $0.isEmpty ? .none : .rows($0) } ?? .loading
    let place = FavoritePlace(box: CGRect(x: 0, y: 50, width: 466, height: 594), anchor: CGRect(x: 56, y: 600, width: 40, height: 40), rows: ok?.count ?? 1, row: 44)
    let path = (c["touch"] as! [Any]).map { p -> CGPoint in let n = nums(p); return CGPoint(x: n[0], y: n[1]) }
    var t = FavoriteTouch(from: path[0]), ticks = 0
    for (p, h) in zip(path, c["hover"] as! [Any]) {
        if t.move(p, place, lines, offset: place.start) { ticks += 1 }
        check(t.hover == h as? Int, "\(name): lit at \(p)", t.hover as Any)
    }
    check(ticks == c["ticks"] as! Int, "\(name): ticks", ticks)
    let end: String = switch t.end(lines) { case .pick(let i): "pick:\(i)"; case .full: "full"; case .cancel: "cancel"; case .stay: "stay" }
    check(end == c["end"] as! String, "\(name): let go", end)
}

// longer than its room: it starts with the first row next to the finger, and a finger held at its top brings the rest
let long = FavoritePlace(box: CGRect(x: 0, y: 50, width: 466, height: 594), anchor: CGRect(x: 56, y: 320, width: 40, height: 40), rows: 12, row: 44)
let low = CGPoint(x: 80, y: long.frame.maxY - 10), high = CGPoint(x: 80, y: long.frame.minY + 10)
check(long.row(at: low, offset: long.start) == 0, "the first one is the lowest")
check(long.scrolls(at: low, offset: long.start) == 0, "nothing is below it")
check(long.scrolls(at: high, offset: long.start) < 0, "held at the top: up")
check(long.scrolls(at: high, offset: 0) == 0 && long.row(at: high, offset: 0) == 11, "until the last one")
check(long.scrolls(at: low, offset: 0) > 0, "and back down")
check(long.scrolls(at: CGPoint(x: 80, y: long.frame.midY), offset: 100) == 0, "the middle holds still")
check(long.scrolls(at: CGPoint(x: 400, y: long.frame.minY + 10), offset: 100) == 0, "a finger beside it does not scroll")
// the list moves under a still finger: another row is lit, and that one is picked
var held = FavoriteTouch(from: CGPoint(x: 76, y: 340))
let all = FavoriteTouch.Lines.rows(Array(repeating: true, count: 12))
_ = held.move(high, long, all, offset: long.start); let first = held.hover
check(held.move(high, long, all, offset: long.start - 44) && held.hover == first! + 1, "scrolled by a row", held)
check(held.end(all) == .pick(first! + 1), "the lit one is picked")
// rows that come in under a still finger are not picked
var early = FavoriteTouch(from: CGPoint(x: 76, y: 340)); _ = early.move(low, long, .loading, offset: 0)
check(early.end(all) == .cancel, "it was not lit", early.end(all))

print("favorite models: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
