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

    static func normRoot(_ root: String) -> String {
        var s = root.replacingOccurrences(of: "\\", with: "/")
        while s.count > 1 && s.hasSuffix("/") { s.removeLast() }
        return s
    }

    static func isAbsPath(_ path: String) -> Bool {
        let p = path.replacingOccurrences(of: "\\", with: "/")
        if p.hasPrefix("/") { return true }
        let bytes = Array(p.utf8)
        return bytes.count >= 3 && ((bytes[0] >= 65 && bytes[0] <= 90) || (bytes[0] >= 97 && bytes[0] <= 122)) && bytes[1] == 58 && bytes[2] == 47
    }

    /// Clean `.` and `..` segments and convert `\` -> `/` without escaping root prefix.
    static func cleanPath(_ raw: String) -> String? {
        let norm = raw.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/")
        guard !norm.isEmpty, !norm.contains("\0") else { return nil }
        let prefix: String
        let rest: Substring
        if norm.hasPrefix("//") {
            prefix = "//"; rest = norm.dropFirst(2)
        } else if norm.hasPrefix("/") {
            prefix = "/"; rest = norm.dropFirst(1)
        } else if isAbsPath(norm) {
            prefix = String(norm.prefix(3)); rest = norm.dropFirst(3)
        } else {
            prefix = ""; rest = Substring(norm)
        }
        var stack: [String] = []
        for seg in rest.split(separator: "/", omittingEmptySubsequences: false) {
            if seg.isEmpty || seg == "." { continue }
            if seg == ".." {
                if stack.isEmpty { return nil }
                stack.removeLast()
            } else {
                stack.append(String(seg))
            }
        }
        guard !stack.isEmpty else { return nil }
        return prefix + stack.joined(separator: "/")
    }

    static func normalizeWatchPath(_ path: String, root: String) -> String {
        guard !path.isEmpty else { return "" }
        let norm = path.replacingOccurrences(of: "\\", with: "/")
        if isAbsPath(norm) || root.isEmpty { return norm }
        let trimmed = norm.drop(while: { $0 == "/" })
        return normRoot(root) + "/" + trimmed
    }

    static func resolveProjectPath(_ rawFile: String, currentFile: String, root: String = "") -> String? {
        let norm = rawFile.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/")
        guard !norm.isEmpty, !norm.contains("\0") else { return nil }
        let joined: String
        if isAbsPath(norm) {
            joined = norm
        } else {
            let absCur = normalizeWatchPath(currentFile, root: root)
            if let slash = absCur.lastIndex(of: "/") {
                joined = String(absCur[..<slash]) + "/" + norm
            } else if !root.isEmpty {
                joined = normRoot(root) + "/" + norm.drop(while: { $0 == "/" })
            } else {
                joined = norm
            }
        }
        guard let cleaned = cleanPath(joined) else { return nil }
        if !root.isEmpty {
            let r = normRoot(root)
            if cleaned != r && !cleaned.hasPrefix(r + "/") { return nil }
        }
        return cleaned
    }

    static func fileMatches(_ sheetFile: String, _ path: String, root: String = "") -> Bool {
        guard !sheetFile.isEmpty, !path.isEmpty else { return false }
        let a = cleanPath(sheetFile) ?? sheetFile.replacingOccurrences(of: "\\", with: "/")
        let bRaw = normalizeWatchPath(path, root: root)
        let b = cleanPath(bRaw) ?? bRaw
        return a == b || a == path.replacingOccurrences(of: "\\", with: "/")
    }

    /// Bounding box in micrometres `[minX, minY, maxX, maxY]`, normalizing reversed coordinates.
    var boxUm: [Float]? {
        let n = box.split(whereSeparator: { $0.isWhitespace }).compactMap { Float($0) }
        guard n.count == 4, n.allSatisfy(\.isFinite) else { return nil }
        return [min(n[0], n[2]) * 1000, min(n[1], n[3]) * 1000, max(n[0], n[2]) * 1000, max(n[1], n[3]) * 1000]
    }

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
                if let key = fields.first, !key.isEmpty {
                    let rawKey = String(key)
                    let vals = fields.dropFirst().map(String.init)
                    result[rawKey] = vals
                    if let cleaned = cleanPath(rawKey), cleaned != rawKey { result[cleaned] = vals }
                }
            }
            return result
        }
        let rectangles = table(boxes), names = table(refs).mapValues { Set($0.filter { !$0.isEmpty }) }
        var result = [DSheet]()
        var stack: [(file: String, next: Int)] = []
        for line in text.split(separator: "\n") {
            let f = line.split(separator: "\t", omittingEmptySubsequences: false).map(String.init)
            guard f.count >= 4, let depth = Int(f[0]), (0...stack.count).contains(depth) else { continue }
            stack.removeLast(stack.count - depth)
            let rawFile = f[3]
            let file = cleanPath(rawFile) ?? rawFile.replacingOccurrences(of: "\\", with: "/")
            var row = DSheet(depth: depth, cycle: f[1] == "1", name: f[2], file: file)
            row.ordinal = result.count
            row.refs = names[rawFile] ?? names[file] ?? []
            if depth > 0 {
                let parent = stack[depth - 1]
                let cells = rectangles[parent.file] ?? cleanPath(parent.file).flatMap { rectangles[$0] }
                if let cells, cells.indices.contains(parent.next) { row.box = cells[parent.next] }
                stack[depth - 1].next += 1
            }
            stack.append((rawFile, 0))
            result.append(row)
        }
        return result
    }

    static func active(_ rows: [DSheet], path: String, instanceId: String = "", root: String = "", nameHint: String = "") -> DSheet? {
        guard !rows.isEmpty else { return nil }
        if path.isEmpty { return rows.first }
        if !instanceId.isEmpty, let exact = rows.first(where: { $0.id == instanceId && fileMatches($0.file, path, root: root) }) { return exact }
        if !nameHint.isEmpty, let named = rows.first(where: { !$0.cycle && $0.name == nameHint && fileMatches($0.file, path, root: root) }) { return named }
        return rows.first(where: { !$0.cycle && fileMatches($0.file, path, root: root) })
            ?? rows.first(where: { fileMatches($0.file, path, root: root) })
            ?? rows.first
    }

    static func parent(_ rows: [DSheet], of current: DSheet) -> DSheet? {
        guard current.depth > 0, let idx = rows.firstIndex(where: { $0.id == current.id }) else { return nil }
        for j in stride(from: idx - 1, through: 0, by: -1) {
            if rows[j].depth < current.depth { return rows[j] }
        }
        return nil
    }

    static func match(_ rows: [DSheet], path: String, root: String = "") -> DSheet? {
        if path.isEmpty || path == "/" { return rows.first }
        if let file = rows.first(where: { !$0.cycle && fileMatches($0.file, path, root: root) }) { return file }
        if let file = rows.first(where: { fileMatches($0.file, path, root: root) }) { return file }
        let segments = path.split(separator: "/").map(String.init)
        var trail: [String] = []
        for row in rows where row.depth > 0 {
            guard row.depth <= trail.count + 1 else { continue }
            trail = Array(trail.prefix(row.depth - 1)) + [row.name]
            if !row.cycle && trail == segments { return row }
        }
        return nil
    }

    static func children(_ rows: [DSheet], of file: String, instanceId: String = "", root: String = "", nameHint: String = "") -> [DSheet] {
        guard !rows.isEmpty else { return [] }
        let index: Int?
        if file.isEmpty {
            index = 0
        } else if !instanceId.isEmpty, let exact = rows.firstIndex(where: { $0.id == instanceId && fileMatches($0.file, file, root: root) }) {
            index = exact
        } else if !nameHint.isEmpty, let named = rows.firstIndex(where: { !$0.cycle && $0.name == nameHint && fileMatches($0.file, file, root: root) }) {
            index = named
        } else {
            index = rows.firstIndex(where: { !$0.cycle && fileMatches($0.file, file, root: root) })
                ?? rows.firstIndex(where: { fileMatches($0.file, file, root: root) })
        }
        guard let index else { return [] }
        let depth = rows[index].depth
        return rows.dropFirst(index + 1).prefix { $0.depth > depth }.filter { $0.depth == depth + 1 && !$0.cycle }
    }

    /// Pick the smallest direct child sheet box containing `(xUm, yUm)`.
    static func pickHit(_ hits: [(value: String, box: [Float])], xUm: Float, yUm: Float) -> String? {
        guard xUm.isFinite, yUm.isFinite else { return nil }
        return hits.filter { h in
            h.box.count >= 4 && xUm >= h.box[0] && xUm <= h.box[2] && yUm >= h.box[1] && yUm <= h.box[3]
        }.min(by: {
            ($0.box[2] - $0.box[0]) * ($0.box[3] - $0.box[1]) < ($1.box[2] - $1.box[0]) * ($1.box[3] - $1.box[1])
        })?.value
    }

    /// Resolve an "Open sheet" target from a picked `viewer.info` string (`sheet;name=...;file=...`).
    static func sheetTarget(info: String, sheets: [DSheet], currentFile: String, instanceId: String = "", root: String = "") -> String? {
        let head = String(info.split(separator: "\0", maxSplits: 1, omittingEmptySubsequences: false).first ?? "")
        let parts = head.split(separator: ";").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard let kind = parts.first(where: { !$0.contains("=") }), kind.lowercased() == "sheet" else { return nil }
        var rawFile = ""
        var name = ""
        for p in parts {
            guard let eq = p.firstIndex(of: "=") else { continue }
            let k = String(p[..<eq]).trimmingCharacters(in: .whitespaces)
            let v = String(p[p.index(after: eq)...]).trimmingCharacters(in: .whitespaces)
            if k == "file" && rawFile.isEmpty { rawFile = v }
            if k == "name" && name.isEmpty { name = v }
        }
        guard !rawFile.isEmpty, let resolved = resolveProjectPath(rawFile, currentFile: currentFile, root: root) else { return nil }
        let kids = children(sheets, of: currentFile, instanceId: instanceId, root: root)
        if let matched = kids.first(where: { !name.isEmpty && $0.name == name && fileMatches($0.file, resolved, root: root) })
            ?? kids.first(where: { fileMatches($0.file, resolved, root: root) })
            ?? (kids.isEmpty ? (sheets.first(where: { !$0.cycle && !name.isEmpty && $0.name == name && fileMatches($0.file, resolved, root: root) })
                ?? sheets.first(where: { !$0.cycle && fileMatches($0.file, resolved, root: root) })) : nil) {
            return matched.id
        }
        return resolved
    }
}

/// Per-project-root sheet hierarchy store with generation ordering and reconnect reset.
struct DesignHierarchy {
    private struct Entry { var generation: Int64; var rows: [DSheet] }
    private var byRoot: [String: Entry] = [:]

    mutating func receive(_ message: [String: Any]) {
        guard (message["slot"] as? String ?? "").isEmpty,
              let project = message["root"] as? String, let text = message["rows"] as? String,
              let next = Int64(message["gen"] as? String ?? "") else { return }
        let key = DSheet.normRoot(project)
        if let prev = byRoot[key], next > 0, prev.generation > 0, next < prev.generation { return }
        let rows = DSheet.rows(text, boxes: message["boxes"] as? String ?? "", refs: message["refs"] as? String ?? "")
        byRoot[key] = Entry(generation: next, rows: rows)
    }

    mutating func resetGenerations() {
        for k in byRoot.keys { byRoot[k]?.generation = 0 }
    }

    func sheets(root project: String, top: String, current: String = "") -> [DSheet] {
        let key = DSheet.normRoot(project)
        guard let rows = byRoot[key]?.rows ?? (byRoot.count == 1 ? byRoot[""]?.rows : nil), !rows.isEmpty else { return [] }
        if !current.isEmpty && rows.contains(where: { DSheet.fileMatches($0.file, current, root: project) }) {
            return rows
        }
        if !top.isEmpty, let first = rows.first, DSheet.fileMatches(first.file, top, root: project) {
            return rows
        }
        return top.isEmpty && current.isEmpty ? rows : []
    }
}
