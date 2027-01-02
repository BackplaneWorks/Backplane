import CoreGraphics
import Foundation
import simd

// What a finger does in a design viewer, and the marks it draws: where they are, which of them a finger took hold of, and what a drag makes of it.
// Pure: no UIKit (Tests/DesignMarksTests.swift). Android's DesignMarks.kt and the web's marks.ts follow the same rules.

/// What one finger does. Two fingers move and zoom the view in every one of them.
enum ViewerMode: Hashable {
    case move, select, mark(DesignMark.Tool)
    var tool: DesignMark.Tool? { if case .mark(let t) = self { t } else { nil } }
    var id: String { switch self { case .move: "move"; case .select: "select"; case .mark(let t): t.rawValue.lowercased() } }

    /// The modes with a button of their own, and the rest, behind one. `selects`: a finger can pick things here. `marks`: there is a thread to send marks to.
    static func main(selects: Bool, marks: Bool) -> [ViewerMode] {
        [.move] + (selects ? [.select] : []) + (marks ? [.mark(.text), .mark(.box), .mark(.arrow)] : [])
    }
    static let more: [ViewerMode] = [.mark(.pen), .mark(.pin), .mark(.zone)]
}

/// One mark, in design mm. On a model it has an `anchor`, the place it is about, and its points are mm from there in the plane of the screen: it goes
/// along when the model turns, and always faces the reader.
struct DesignMark: Equatable {
    enum Tool: String, CaseIterable {
        case pen = "Pen", arrow = "Arrow", pin = "Pin", box = "Box", zone = "Polygon", text = "Text"
    }
    let tool: Tool
    var points: [[Float]]
    var label = ""
    /// A text box: the height of its letters.
    var letter: Float = 0
    /// µm, as the model is.
    var anchor: SIMD3<Float>?

    /// Drag a diagonal for a rectangular keepout, or trace the boundary for a freeform one.
    func completed() -> DesignMark? {
        guard let a = points.first, let b = points.last else { return nil }
        switch tool {
        case .arrow: return a == b ? nil : self
        case .box, .text: return a[0] == b[0] || a[1] == b[1] ? nil : self
        case .zone:
            let dx = b[0] - a[0], dy = b[1] - a[1]
            let tolerance = (dx * dx + dy * dy) * 0.04
            let traced = points.contains { q in
                abs((q[0] - a[0]) * dy - (q[1] - a[1]) * dx) > tolerance
            }
            if traced || (a == b && points.count > 3) { return self }
            guard dx != 0, dy != 0 else { return nil }
            var rectangle = self
            rectangle.points = [a, [b[0], a[1]], b, [a[0], b[1]]]
            return rectangle
        case .pin, .pen: return self
        }
    }

    var intent: String { tool == .zone ? "Keepout" : "Issue" }
    var color: Int { tool == .zone ? 0xffaa22 : 0xff465a }
    var fields: [String: Any] {
        var f: [String: Any] = ["tool": tool.rawValue, "points": points, "intent": intent, "color": color, "stroke_px": 2.6]
        if tool == .text { f["text_mm"] = letter }
        return f
    }

    var bounds: (min: SIMD2<Float>, max: SIMD2<Float>) {
        let all = points.map { SIMD2($0[0], $0[1]) }
        let first = all.first ?? .zero
        return (all.reduce(first) { simd_min($0, $1) }, all.reduce(first) { simd_max($0, $1) })
    }
    mutating func shift(_ d: SIMD2<Float>) { points = points.map { [$0[0] + d.x, $0[1] + d.y] } }
}

/// What a finger took hold of.
enum MarkGrip: Equatable {
    case body(Int), handle(Int, Int)
    var mark: Int { switch self { case .body(let i), .handle(let i, _): i } }
}

enum MarkTouch {
    /// A finger's reach around a handle, and around a line.
    static let handle: CGFloat = 26, line: CGFloat = 16
    /// Less than this is a tap.
    static let slop: CGFloat = 8

    /// Where the handles of a mark are, in the view: both ends of an arrow, the corners of a box, and the middle of a text box's right side (its width; the letters have buttons).
    static func handles(_ m: DesignMark, _ v: DesignViewport) -> [CGPoint] {
        guard m.points.count >= 2 else { return [] }
        let a = v.screen(m.points[0]), b = v.screen(m.points[1])
        switch m.tool {
        case .arrow: return [a, b]
        case .box: return [a, CGPoint(x: b.x, y: a.y), b, CGPoint(x: a.x, y: b.y)]
        case .text: return [CGPoint(x: max(a.x, b.x), y: (a.y + b.y) / 2)]
        default: return []
        }
    }
    /// Where the small bar of a mark stands: over it, else under it, else inside the view's end. Never on its handles, nor on the page's own buttons (`top` and `bottom`).
    static func barY(_ r: CGRect, height h: CGFloat, top: CGFloat, bottom: CGFloat) -> CGFloat {
        r.minY - h - 22 >= top ? r.minY - h - 22 : r.maxY + 22 + h <= bottom ? r.maxY + 22 : max(top, bottom - h)
    }
    static func rect(_ m: DesignMark, _ v: DesignViewport) -> CGRect {
        let b = m.bounds, p = v.screen([b.min.x, b.min.y]), q = v.screen([b.max.x, b.max.y])
        return CGRect(x: p.x, y: p.y, width: q.x - p.x, height: q.y - p.y)
    }
    static func far(_ p: CGPoint, _ a: CGPoint, _ b: CGPoint) -> CGFloat {
        let dx = b.x - a.x, dy = b.y - a.y, l = dx * dx + dy * dy
        let t = l == 0 ? 0 : min(1, max(0, ((p.x - a.x) * dx + (p.y - a.y) * dy) / l))
        return hypot(p.x - a.x - t * dx, p.y - a.y - t * dy)
    }
    private static func touches(_ p: CGPoint, _ m: DesignMark, _ v: DesignViewport) -> Bool {
        switch m.tool {
        case .pin: return hypot(p.x - v.screen(m.points[0]).x, p.y - v.screen(m.points[0]).y) <= 24
        // a box is taken by its frame or its inside: on a phone nobody hits a thin line
        case .box, .text, .zone: return rect(m, v).insetBy(dx: -line, dy: -line).contains(p)
        case .arrow, .pen:
            let s = m.points.map(v.screen)
            return s.count == 1 ? hypot(p.x - s[0].x, p.y - s[0].y) <= line : zip(s, s.dropFirst()).contains { far(p, $0, $1) <= line }
        }
    }
    /// What is under a finger: the selected mark first (its handles, then itself), then the others from the top. `only`: nothing but the selected one.
    /// A small mark's handles give way in its middle, so it can still be moved.
    static func grip(_ p: CGPoint, _ marks: [DesignMark], selected: Int?, only: Bool = false, _ lens: (DesignMark) -> DesignViewport?) -> MarkGrip? {
        if let i = selected, marks.indices.contains(i), let v = lens(marks[i]) {
            let hs = handles(marks[i], v)
            if let (h, d) = hs.enumerated().map({ ($0.offset, hypot(p.x - $0.element.x, p.y - $0.element.y)) }).min(by: { $0.1 < $1.1 }) {
                let r = rect(marks[i], v)
                let size = marks[i].tool == .arrow ? hypot(r.width, r.height) : marks[i].tool == .text ? r.width : min(r.width, r.height)
                let inside = marks[i].tool == .arrow ? far(p, hs[0], hs[1]) < line / 2 : r.contains(p)
                if d <= (inside ? min(handle, size * 0.33) : handle) { return .handle(i, h) }
            }
            if touches(p, marks[i], v) { return .body(i) }
        }
        if only { return nil }
        // the smallest under the finger: a note inside a large box is still reached
        let hit = marks.indices.filter { i in i != selected && lens(marks[i]).map { touches(p, marks[i], $0) } == true }
        return hit.min { a, b in
            func area(_ i: Int) -> Float { let b = marks[i].bounds; return (b.max.x - b.min.x) * (b.max.y - b.min.y) }
            return area(a) == area(b) ? a > b : area(a) < area(b)
        }.map { .body($0) }
    }

    /// The mark after the finger that took `grip` has gone `by` (points of the view).
    static func dragged(_ m: DesignMark, _ grip: MarkGrip, by d: CGSize, _ v: DesignViewport) -> DesignMark {
        var m = m
        let mm = SIMD2(Float(d.width), Float(d.height)) / (v.scale * 1000)
        switch grip {
        case .body: m.shift(mm)
        case .handle(_, let h):
            switch m.tool {
            case .arrow: m.points[h] = [m.points[h][0] + mm.x, m.points[h][1] + mm.y]
            case .box:
                // the corners go a, (b.x a.y), b, (a.x b.y): two of them share each side
                m.points[h == 0 || h == 3 ? 0 : 1][0] += mm.x
                m.points[h == 0 || h == 1 ? 0 : 1][1] += mm.y
            case .text: m.points[1][0] = max(m.points[0][0] + 48 / (v.scale * 1000), m.points[1][0] + mm.x)
            default: break
            }
        }
        return m
    }

    /// A tap with a tool: the mark of a good size for a thumb, all of it in the view, then changed with its handles.
    static func placed(_ tool: DesignMark.Tool, at p: CGPoint, _ v: DesignViewport) -> DesignMark {
        func mark(_ r: CGRect) -> DesignMark {
            let room = CGRect(origin: .zero, size: v.size).insetBy(dx: 12, dy: 12)
            let w = min(r.width, room.width), h = min(r.height, room.height)
            let x = min(max(r.minX, room.minX), room.maxX - w), y = min(max(r.minY, room.minY), room.maxY - h)
            return DesignMark(tool: tool, points: [v.mm(CGPoint(x: x, y: y)), v.mm(CGPoint(x: x + w, y: y + h))])
        }
        switch tool {
        case .pin, .pen: return DesignMark(tool: tool, points: [v.mm(p)])
        case .box: return mark(CGRect(x: p.x - 60, y: p.y - 40, width: 120, height: 80))
        case .zone: let m = mark(CGRect(x: p.x - 60, y: p.y - 40, width: 120, height: 80)); return m.completed() ?? m
        case .text:
            var m = mark(CGRect(x: p.x - 20, y: p.y - 18, width: 200, height: 36))
            m.letter = letters / (v.scale * 1000)
            return m
        case .arrow:
            // its point where the finger is, its tail on the side with more room
            let dx: CGFloat = p.x < v.size.width / 2 ? 64 : -64, dy: CGFloat = p.y < v.size.height / 2 ? 64 : -64
            return DesignMark(tool: .arrow, points: [v.mm(CGPoint(x: p.x + dx, y: p.y + dy)), v.mm(p)])
        }
    }
    /// The letters of a new text box, in points of the view: a size that reads at the zoom it was written at.
    static let letters: Float = 17

    /// A mark on a model is about another place now: the same picture on the screen, from there.
    static func anchored(_ m: DesignMark, from old: DesignViewport, to anchor: SIMD3<Float>, _ new: DesignViewport) -> DesignMark {
        var m = m
        m.points = m.points.map { new.mm(old.screen($0)) }
        m.letter *= old.scale / new.scale
        m.anchor = anchor
        return m
    }
    /// The place a mark is about: an arrow's point, a box's middle.
    static func about(_ m: DesignMark, _ v: DesignViewport) -> CGPoint {
        if m.tool == .arrow || m.tool == .pin { return v.screen(m.points.last!) }
        let r = rect(m, v)
        return CGPoint(x: r.midX, y: r.midY)
    }
}

/// The marks of one file, the one in hand, and the steps back.
struct MarkBook: Equatable {
    private(set) var marks: [DesignMark] = []
    var selected: Int?
    private var past: [[DesignMark]] = []
    static let most = 99, mostPoints = 8192

    var used: Int { marks.reduce(0) { $0 + $1.points.count } }
    var full: Bool { marks.count >= Self.most || used >= Self.mostPoints }
    var canUndo: Bool { !past.isEmpty }

    private mutating func step() { past.append(marks); if past.count > 100 { past.removeFirst() } }
    /// A new mark, in hand from the start.
    @discardableResult mutating func add(_ m: DesignMark) -> Int? {
        guard marks.count < Self.most, used + m.points.count <= Self.mostPoints else { return nil }
        step(); marks.append(m); selected = marks.count - 1
        return selected
    }
    mutating func set(_ i: Int, _ m: DesignMark) {
        guard marks.indices.contains(i), marks[i] != m else { return }
        step(); marks[i] = m
    }
    /// While a finger drags: no step yet. At its end the mark is put back the same way, and `set` makes the whole drag one step.
    mutating func drag(_ i: Int, _ m: DesignMark) { if marks.indices.contains(i) { marks[i] = m } }
    /// Words typed into a mark: all of the typing is one step back.
    mutating func write(_ i: Int, _ m: DesignMark, first: Bool) {
        guard marks.indices.contains(i), marks[i] != m else { return }
        if first { step() }
        marks[i] = m
    }
    mutating func remove(_ i: Int) {
        guard marks.indices.contains(i) else { return }
        step(); marks.remove(at: i); selected = nil
    }
    /// A text box left without a word is taken away, and placing it was no step.
    mutating func drop(empty i: Int) {
        guard marks.indices.contains(i), marks[i].tool == .text, marks[i].label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        marks.remove(at: i); selected = nil
        if past.last == marks { past.removeLast() }
    }
    mutating func clear() { if !marks.isEmpty { step(); marks = []; selected = nil } }
    mutating func undo() { if let last = past.popLast() { marks = last; selected = nil } }
}

/// The message. A hub that draws markup itself gets the geometry; on a model, and for what no plot has, a picture goes with these lines.
enum MarkupWords {
    static func number(_ v: Float) -> String {
        let s = String(format: "%.2f", locale: Locale(identifier: "en_US_POSIX"), Double(v))
        return s == "-0.00" ? "0.00" : s
    }
    private static func line(_ s: String) -> String {
        String(s.map { $0.isNewline || $0 == "\t" ? " " : $0 == "[" ? "(" : $0 == "]" ? ")" : $0 })
    }
    /// An older hub knows no text box: it gets a box with the first words, and all of them in the note.
    static func plain(_ marks: [DesignMark], note: String) -> (marks: [DesignMark], note: String) {
        var extra: [String] = []
        let out = marks.enumerated().map { i, m -> DesignMark in
            guard m.tool == .text else { return m }
            extra.append("\(i + 1). " + line(m.label))
            return DesignMark(tool: .box, points: m.points, label: DesignFocus.clipped(m.label, bytes: 200))
        }
        return (out, ([note] + extra).filter { !$0.isEmpty }.joined(separator: "\n"))
    }
    /// English and exact, as the selection's lines are: an agent reads it. `view`: "3D view", "model", "Gerber files".
    static func block(_ marks: [DesignMark], view: String, file: String) -> String {
        let names: [DesignMark.Tool: String] = [.pen: "drawing", .arrow: "arrow", .pin: "pin", .box: "box", .zone: "keepout area", .text: "text"]
        var out = ["[markup: \(view)\(file.isEmpty ? "" : " " + line(file)), in the picture]"]
        for (i, m) in marks.enumerated() {
            let at: String
            if let a = m.anchor { at = "at model \(number(a.x / 1000)), \(number(a.y / 1000)), \(number(a.z / 1000)) mm" }
            else if m.tool == .arrow || m.tool == .pin, let p = m.points.last { at = "at \(number(p[0])), \(number(p[1])) mm" }
            else { let b = m.bounds; at = "\(number(b.min.x)),\(number(b.min.y)) → \(number(b.max.x)),\(number(b.max.y)) mm" }
            out.append("\(i + 1). \(names[m.tool] ?? "") \(at)\(m.label.isEmpty ? "" : ": " + line(m.label))")
        }
        return out.joined(separator: "\n")
    }
}

/// Where a line of sight meets a model's triangles (x y z nx ny nz per vertex, three vertices each).
enum MeshRay {
    static func hit(_ v: [Float], from o: SIMD3<Float>, along d: SIMD3<Float>, skip: [Range<Int>] = []) -> Float? {
        var best = Float.infinity
        v.withUnsafeBufferPointer { b in
            var i = 0
            let n = b.count / 6
            while i + 2 < n {
                if let gap = skip.first(where: { $0.contains(i) }) { i = max(gap.upperBound, i + 3); continue }
                let k = i * 6
                let p = SIMD3(b[k], b[k + 1], b[k + 2])
                let e = SIMD3(b[k + 6], b[k + 7], b[k + 8]) - p, f = SIMD3(b[k + 12], b[k + 13], b[k + 14]) - p
                i += 3
                let q = simd_cross(d, f), det = simd_dot(e, q)
                if abs(det) < 1e-9 { continue }
                let s = o - p, u = simd_dot(s, q) / det
                if u < 0 || u > 1 { continue }
                let r = simd_cross(s, e), w = simd_dot(d, r) / det
                if w < 0 || u + w > 1 { continue }
                let t = simd_dot(f, r) / det
                if t > 0, t < best { best = t }
            }
        }
        return best.isFinite ? best : nil
    }
}
