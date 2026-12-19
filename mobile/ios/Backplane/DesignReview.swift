import Foundation

/// The plot uses µm, UIKit uses points and both review APIs use design mm (Y down).
struct DesignViewport {
    var size: CGSize
    var offset: SIMD2<Float>
    var scale: Float

    func mm(_ point: CGPoint) -> [Float] {
        let p = (SIMD2(Float(point.x), Float(point.y)) - offset) / (scale * 1000)
        return [p.x, p.y]
    }

    func screen(_ mm: [Float]) -> CGPoint {
        let p = SIMD2(mm[0], mm[1]) * (scale * 1000) + offset
        return CGPoint(x: CGFloat(p.x), y: CGFloat(p.y))
    }

    /// Leave room for the plot tools and the inspector, even for board-wide nets.
    mutating func focus(_ box: SIMD4<Float>, minimum: Float) {
        let w = Float(size.width), h = Float(size.height)
        let top = min(52, h * 0.24)
        let bottom = min(245, h * 0.46) + 16
        let usable = max(1, h - top - bottom)
        let zoom = min(w / max(8000, box.z - box.x), usable / max(8000, box.w - box.y))
        scale = max(minimum, zoom * 0.83)
        let center = SIMD2(box.x + box.z, box.y + box.w) / 2
        offset = SIMD2(w / 2, top + usable / 2) - center * scale
    }

    var fields: [String: Any] {
        ["center": mm(CGPoint(x: size.width / 2, y: size.height / 2)),
         "scale": scale * 1000, "size": [size.width, size.height]]
    }
}

struct DesignMark {
    enum Tool: String, CaseIterable {
        case pen = "Pen", arrow = "Arrow", pin = "Pin", box = "Box", zone = "Polygon"
    }
    let tool: Tool
    var points: [[Float]]
    var label = ""

    /// Drag a diagonal for a rectangular keepout, or trace the boundary for a freeform one.
    func completed() -> DesignMark? {
        guard let a = points.first, let b = points.last else { return nil }
        switch tool {
        case .arrow: return a == b ? nil : self
        case .box: return a[0] == b[0] || a[1] == b[1] ? nil : self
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
        ["tool": tool.rawValue, "points": points, "intent": intent, "color": color, "stroke_px": 2.6]
    }
}

struct DesignFocus: Equatable, Identifiable {
    let id = UUID()
    var name = "ref"
    var value = ""
    var source = ""
    var point: [Float]?
    var title = ""
    var page = ""

    func probeValue(for target: String) -> String? {
        switch name {
        case "g":
            guard source == target || target.hasPrefix("0|") else { return nil }
            return source + "\u{1}" + value
        case "net" where source.hasPrefix("0|") && target.hasPrefix("1|"):
            return source + "\u{1}" + value
        default: return value
        }
    }

    static func clipped(_ text: String, bytes: Int) -> String {
        guard text.utf8.count > bytes else { return text }
        var result = ""
        for character in text {
            if result.utf8.count + String(character).utf8.count > bytes { break }
            result.append(character)
        }
        return result
    }

    static func relative(_ file: String, root: String) -> String {
        let path = file.replacingOccurrences(of: "\\", with: "/")
        let prefix = root.replacingOccurrences(of: "\\", with: "/") + "/"
        return path.hasPrefix(prefix) ? String(path.dropFirst(prefix.count)) : path
    }
}

struct DesignMatches: Decodable { let matches: [[Int]] }

struct DesignFindings: Decodable {
    struct Anchor: Decodable {
        let doc: String
        let reference, net, sheet: String?
        let x, y: Float?
        var page: String {
            if doc == "sch" { return "Schematic" }
            return doc == "file" && x != nil && y != nil ? "Gerbers" : "Board"
        }
        var focus: DesignFocus? {
            if let x, let y { return DesignFocus(point: [x, y]) }
            if let reference, !reference.isEmpty { return DesignFocus(value: reference) }
            if let net, !net.isEmpty { return DesignFocus(name: "net", value: net) }
            return nil
        }
    }
    struct Finding: Decodable { let id: String; let anchors: [Anchor] }
    let findings: [Finding]
    let total: Int
}

/// The second column flags a cycle. Several sibling instances can use the same file.
struct DSheet: Identifiable, Equatable {
    var depth: Int
    var cycle: Bool
    var name: String
    var file: String
    var box = ""
    var refs = Set<String>()
    var ordinal = 0
    var id: String { file + "|" + String(ordinal) }

    /// The sheets above row `i` (its parent's name, theirs...), outermost first, without the top sheet: "Power / Regulators" (the desktop's sheets.rs `path`).
    static func path(_ sheets: [DSheet], _ i: Int) -> String {
        guard sheets.indices.contains(i) else { return "" }
        var d = sheets[i].depth; var up: [String] = []
        for s in sheets[..<i].reversed() where s.depth < d { d = s.depth; if d == 0 { break }; up.append(s.name) }
        return up.reversed().joined(separator: " / ")
    }
    /// The hub sends pre-order rows and one list of boxes per parent, in child order.
    static func rows(_ text: String, boxes: String = "", refs: String = "") -> [DSheet] {
        func table(_ text: String) -> [String: [String]] {
            var result = [String: [String]]()
            for line in text.split(separator: "\n") {
                let fields = line.split(separator: "\t", omittingEmptySubsequences: false)
                if let key = fields.first { result[String(key)] = fields.dropFirst().map(String.init) }
            }
            return result
        }
        let rectangles = table(boxes), names = table(refs).mapValues { Set($0) }
        var result = [DSheet]()
        var stack: [(file: String, next: Int)] = []
        for line in text.split(separator: "\n") {
            let f = line.split(separator: "\t", omittingEmptySubsequences: false).map(String.init)
            guard f.count >= 4, let depth = Int(f[0]), (0...stack.count).contains(depth) else { continue }
            stack.removeLast(stack.count - depth)
            var row = DSheet(depth: depth, cycle: f[1] == "1", name: f[2], file: f[3])
            row.ordinal = result.count
            row.refs = names[row.file] ?? []
            if depth > 0 {
                let parent = stack[depth - 1]
                if let cells = rectangles[parent.file], cells.indices.contains(parent.next) { row.box = cells[parent.next] }
                stack[depth - 1].next += 1
            }
            stack.append((row.file, 0))
            result.append(row)
        }
        return result
    }
    static func match(_ rows: [DSheet], path: String) -> DSheet? {
        if path.isEmpty || path == "/" { return rows.first }
        if let file = rows.first(where: { $0.file == path }) { return file }
        let segments = path.split(separator: "/").map(String.init)
        var trail: [String] = []
        for row in rows where row.depth > 0 {
            guard row.depth <= trail.count + 1 else { continue }
            trail = Array(trail.prefix(row.depth - 1)) + [row.name]
            if !row.cycle && trail == segments { return row }
        }
        return nil
    }

    static func children(_ rows: [DSheet], of file: String) -> [DSheet] {
        guard let index = rows.firstIndex(where: { $0.file == file }) else { return [] }
        let depth = rows[index].depth
        return rows.dropFirst(index + 1).prefix { $0.depth > depth }.filter { $0.depth == depth + 1 && !$0.cycle }
    }
}

/// A connection owns one live sheet tree. A reconnect starts a new generation sequence.
struct DesignHierarchy {
    private var root = ""
    private var generation: Int64 = 0
    private var rows: [DSheet] = []

    mutating func receive(_ message: [String: Any]) {
        guard (message["slot"] as? String ?? "").isEmpty,
              let project = message["root"] as? String, let text = message["rows"] as? String,
              let next = Int64(message["gen"] as? String ?? ""), next >= generation else { return }
        root = project
        generation = next
        rows = DSheet.rows(text, boxes: message["boxes"] as? String ?? "", refs: message["refs"] as? String ?? "")
    }

    func sheets(root project: String, top: String) -> [DSheet] {
        project == root && rows.first?.file == top ? rows : []
    }
}
