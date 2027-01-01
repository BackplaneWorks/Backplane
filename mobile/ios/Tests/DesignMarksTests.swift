import CoreGraphics
import Foundation
import simd

// swiftc DesignMarks.swift DesignReview.swift main.swift (scripts/mobile/ios-unit-tests.sh): the viewer's modes, and marks placed, held, dragged,
// typed and undone the way a thumb does it.
var failed = 0
func check(_ ok: Bool, _ what: String) { if !ok { failed += 1; print("FAIL", what) } }
func near(_ a: Float, _ b: Float, _ e: Float = 0.01) -> Bool { abs(a - b) < e }

let view = DesignViewport(size: CGSize(width: 390, height: 600), offset: SIMD2(10, 20), scale: 0.004) // 4 pt a mm
let lens: (DesignMark) -> DesignViewport? = { _ in view }
func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x, y: y) }

// modes
do {
    check(ViewerMode.main(selects: true, marks: true).map(\.id) == ["move", "select", "text", "box", "arrow"], "the five buttons, in order")
    check(ViewerMode.main(selects: false, marks: false) == [.move], "nothing to choose without a thread")
    check(ViewerMode.more.allSatisfy { $0.tool != nil }, "the rest are tools")
}
// a tap places a mark of a thumb's size, all of it in the view
do {
    for p in [at(5, 5), at(385, 595), at(200, 300)] {
        for t in [DesignMark.Tool.box, .text, .arrow] {
            let m = MarkTouch.placed(t, at: p, view), r = MarkTouch.rect(m, view)
            check(CGRect(x: 0, y: 0, width: 390, height: 600).contains(r), "\(t) at \(p) is in the view: \(r)")
            check(m.completed() != nil, "\(t) is whole")
        }
    }
    let a = MarkTouch.placed(.arrow, at: at(200, 300), view), tip = view.screen(a.points[1])
    check(hypot(tip.x - 200, tip.y - 300) < 0.1, "an arrow's point is where the finger was")
    let t = MarkTouch.placed(.text, at: at(200, 300), view)
    check(near(t.letter * view.scale * 1000, MarkTouch.letters), "letters readable at this zoom")
}
// grips: handles of the mark in hand first, its middle moves it, others by their inside, the smallest on top
do {
    var big = MarkTouch.placed(.box, at: at(200, 300), view)
    big.points = [view.mm(at(50, 100)), view.mm(at(350, 500))]
    let small = MarkTouch.placed(.box, at: at(200, 300), view) // 140..260, 260..340
    let marks = [big, small]
    check(MarkTouch.grip(at(200, 300), marks, selected: nil, lens) == .body(1), "the small one inside the large one")
    check(MarkTouch.grip(at(60, 480), marks, selected: nil, lens) == .body(0), "the large one by its inside")
    check(MarkTouch.grip(at(142, 262), marks, selected: 1, lens) == .handle(1, 0), "a corner of the one in hand")
    check(MarkTouch.grip(at(256, 344), marks, selected: 1, lens) == .handle(1, 2), "the far corner, from outside")
    check(MarkTouch.grip(at(200, 300), marks, selected: 1, lens) == .body(1), "its middle")
    check(MarkTouch.grip(at(60, 480), marks, selected: 1, only: true, lens) == nil, "only the one in hand while the finger moves the view")
    check(MarkTouch.grip(at(20, 30), marks, selected: 1, lens) == nil, "nothing there")
    var tiny = small; tiny.points = [view.mm(at(190, 290)), view.mm(at(214, 314))]
    check(MarkTouch.grip(at(202, 302), [tiny], selected: 0, lens) == .body(0), "a tiny box can still be moved by its middle")
    check(MarkTouch.grip(at(182, 282), [tiny], selected: 0, lens) == .handle(0, 0), "and resized from outside")
    check(MarkTouch.grip(at(202, 302), [tiny], selected: 0) { _ in nil } == nil, "a mark behind the camera has no grip")
}
// drags
do {
    let box = MarkTouch.placed(.box, at: at(200, 300), view), r = MarkTouch.rect(box, view)
    func drag(_ g: MarkGrip, _ dx: CGFloat, _ dy: CGFloat, _ m: DesignMark) -> CGRect { MarkTouch.rect(MarkTouch.dragged(m, g, by: CGSize(width: dx, height: dy), view), view) }
    func same(_ a: CGRect, _ b: CGRect) -> Bool { abs(a.minX - b.minX) + abs(a.minY - b.minY) + abs(a.maxX - b.maxX) + abs(a.maxY - b.maxY) < 0.1 }
    check(same(drag(.body(0), 30, -20, box), r.offsetBy(dx: 30, dy: -20)), "moved")
    check(same(drag(.handle(0, 0), -10, -12, box), CGRect(x: r.minX - 10, y: r.minY - 12, width: r.width + 10, height: r.height + 12)), "corner 0")
    check(same(drag(.handle(0, 1), 10, -12, box), CGRect(x: r.minX, y: r.minY - 12, width: r.width + 10, height: r.height + 12)), "corner 1")
    check(same(drag(.handle(0, 2), 10, 12, box), CGRect(x: r.minX, y: r.minY, width: r.width + 10, height: r.height + 12)), "corner 2")
    check(same(drag(.handle(0, 3), -10, 12, box), CGRect(x: r.minX - 10, y: r.minY, width: r.width + 10, height: r.height + 12)), "corner 3")
    let text = MarkTouch.placed(.text, at: at(200, 300), view)
    check(abs(drag(.handle(0, 0), -900, 0, text).width - 48) < 0.1, "a text box stays wide enough to hold")
    let arrow = MarkTouch.placed(.arrow, at: at(200, 300), view)
    let moved = MarkTouch.dragged(arrow, .handle(0, 1), by: CGSize(width: 40, height: 0), view)
    check(moved.points[0] == arrow.points[0] && near(moved.points[1][0] - arrow.points[1][0], 10), "one end of an arrow")
}
// the book: steps, and what is no step
do {
    var b = MarkBook()
    let m = MarkTouch.placed(.box, at: at(100, 100), view)
    b.add(m); check(b.selected == 0 && b.canUndo, "a new mark is in hand")
    let to = MarkTouch.dragged(m, .body(0), by: CGSize(width: 50, height: 0), view)
    for i in 1...20 { b.drag(0, MarkTouch.dragged(m, .body(0), by: CGSize(width: CGFloat(i), height: 0), view)) }
    b.drag(0, m); b.set(0, to)
    b.undo(); check(b.marks == [m], "a whole drag is one step")
    b.undo(); check(b.marks.isEmpty && !b.canUndo, "and placing it another")
    b.add(MarkTouch.placed(.text, at: at(100, 100), view)); b.drop(empty: 0)
    check(b.marks.isEmpty && !b.canUndo, "an empty text box was never there")
    let i = b.add(MarkTouch.placed(.text, at: at(100, 100), view))!
    var w = b.marks[i]; w.label = "a"; b.write(i, w, first: true); w.label = "ab"; b.write(i, w, first: false)
    b.undo(); check(b.marks.first?.label == "", "typing is one step")
    b.remove(0); b.undo(); check(b.marks.count == 1, "a deleted mark comes back")
    b.clear(); check(b.marks.isEmpty, "all of them gone"); b.undo(); check(b.marks.count == 1, "so do all of them")
    for _ in 0..<200 { b.add(m) }
    check(b.marks.count == MarkBook.most && b.full, "no more than the hub takes")
}
// on a model: the same picture from another place
do {
    let far = DesignViewport(size: view.size, offset: SIMD2(100, 50), scale: 0.002)
    var m = MarkTouch.placed(.text, at: at(200, 300), view); m.anchor = .zero
    let n = MarkTouch.anchored(m, from: view, to: SIMD3(1, 2, 3), far)
    let a = MarkTouch.rect(m, view), c = MarkTouch.rect(n, far)
    check(abs(a.minX - c.minX) < 0.1 && abs(a.maxY - c.maxY) < 0.1 && n.anchor == SIMD3(1, 2, 3), "nothing moves on the screen")
    check(near(m.letter * view.scale, n.letter * far.scale, 1e-5), "nor do its letters change")
    // a triangle across z = 10, seen from below; another behind it
    func tri(_ z: Float) -> [Float] { [-5, -5, z, 0, 0, 1, 5, -5, z, 0, 0, 1, 0, 8, z, 0, 0, 1] }
    let mesh = tri(20) + tri(10)
    check(MeshRay.hit(mesh, from: .zero, along: SIMD3(0, 0, 1)).map { near($0, 10) } == true, "the nearest face")
    check(MeshRay.hit(mesh, from: .zero, along: SIMD3(0, 0, 1), skip: [3..<6]).map { near($0, 20) } == true, "without a hidden body")
    check(MeshRay.hit(mesh, from: .zero, along: SIMD3(0, 0, -1)) == nil, "nothing behind")
    check(MeshRay.hit([], from: .zero, along: SIMD3(0, 0, 1)) == nil, "an empty model")
}
// what is sent
do {
    var t = DesignMark(tool: .text, points: [[1, 2], [30, 9]], label: "Move this [now]\nplease"); t.letter = 2.5
    check(t.fields["tool"] as? String == "Text" && t.fields["text_mm"] as? Float == 2.5, "a text box says its letters' height")
    let old = MarkupWords.plain([t, DesignMark(tool: .arrow, points: [[0, 0], [5, 6]])], note: "Look")
    check(old.marks.map(\.tool) == [.box, .arrow] && old.note == "Look\n1. Move this (now) please", "an older hub gets a box, and every word: \(old.note)")
    var on = DesignMark(tool: .arrow, points: [[0, 0], [5, 6]], label: "here"); on.anchor = SIMD3(1000, -2500, 0)
    let block = MarkupWords.block([t, on], view: "3D view", file: "main.kicad_pcb")
    check(block == "[markup: 3D view main.kicad_pcb, in the picture]\n1. text 1.00,2.00 → 30.00,9.00 mm: Move this (now) please\n2. arrow at model 1.00, -2.50, 0.00 mm: here", block)
}
// the small bar: over the mark, else under it, else at the end, and never on Undo and Send
do {
    func y(_ t: CGFloat, _ b: CGFloat) -> CGFloat { MarkTouch.barY(CGRect(x: 100, y: t, width: 100, height: b - t), height: 46, top: 56, bottom: 318) }
    check(y(200, 260) == 132 && y(100, 180) == 202 && y(109, 279) == 272, "\(y(200, 260)) \(y(100, 180)) \(y(109, 279))")
}
print(failed == 0 ? "ok" : "\(failed) failed")
exit(failed == 0 ? 0 : 1)
