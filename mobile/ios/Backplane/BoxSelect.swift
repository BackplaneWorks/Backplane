import CoreGraphics
import Foundation
import simd

// Box select, and what an agent is working on right now: the hub's answers, the selection as a message carries it, and where a view must move to
// follow an agent. Pure: no UI, no socket (Tests/BoxSelectTests.swift). The plot is in µm, everything on the wire in design mm (Y down).

// MARK: the hub's answers

/// `viewer.box_select`: what a rectangle of a board or schematic holds.
struct BoxSelectReply: Decodable, Equatable {
    var matches: [[Int]] = []
    var refs: [String] = [], nets: [String] = [], pins: [String] = [], symbols: [String] = [], labels: [String] = []
    var tracks: [String] = [], vias: [String] = []
    var sheetPath = ""
    var truncated = false
    /// Exactly the pieces hit: [chunk, piece]. Several pieces can share one info entry, which is all `matches` names.
    var pieces: [[Int]] = []

    private struct Hit: Decodable { var at: Int; var piece: Int? }
    private enum CodingKeys: String, CodingKey {
        case matches, refs, nets, pins, symbols, labels, tracks, vias, truncated, hits, sheetPath = "sheet_path"
    }
    init() {}
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func list(_ k: CodingKeys) -> [String] { (try? c.decode([String].self, forKey: k)) ?? [] }
        matches = (try? c.decode([[Int]].self, forKey: .matches)) ?? []
        refs = list(.refs); nets = list(.nets); pins = list(.pins); symbols = list(.symbols); labels = list(.labels)
        tracks = list(.tracks); vias = list(.vias)
        sheetPath = (try? c.decode(String.self, forKey: .sheetPath)) ?? ""
        truncated = (try? c.decode(Bool.self, forKey: .truncated)) ?? false
        pieces = ((try? c.decode([Hit].self, forKey: .hits)) ?? []).compactMap { h in h.piece.map { [h.at, $0] } }
    }
}

/// `viewer.mech_select`: bodies and mesh faces in a view frustum, numbered as the mesh the phone holds. They are not SolidCraft's ids.
struct MechSelectReply: Decodable, Equatable {
    var bodies: [Int] = [], faces: [Int] = []
    var truncated = false
    private enum CodingKeys: String, CodingKey { case bodies = "hit_bodies", faces = "hit_faces", truncated }
    init() {}
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        bodies = (try? c.decode([Int].self, forKey: .bodies)) ?? []
        faces = (try? c.decode([Int].self, forKey: .faces)) ?? []
        truncated = (try? c.decode(Bool.self, forKey: .truncated)) ?? false
    }
}

// MARK: a selection in the composer

/// What was boxed, waiting in a thread's composer: a chip there, and lines of text under the words when the message goes.
struct DesignSelection: Identifiable, Equatable {
    enum Kind: String { case board, schematic, mech, solidcraft }
    var id = UUID()
    var kind: Kind
    /// From the project's folder.
    var file: String
    /// What names the selection, most telling first (parts, then nets; bodies and faces of a model).
    var names: [String]
    /// The lines of the message: what each list is, and its items.
    var facts: [(String, [String])]
    var layers: [String] = []
    /// x0 y0 x1 y1 in design mm; empty for a model.
    var box: [Double] = []
    var truncated = false
    /// The cropped view, as it waits among the thread's pictures.
    var image: Data?

    static func == (a: DesignSelection, b: DesignSelection) -> Bool { a.id == b.id }

    /// The most items a list puts in a message: past it the count says the rest.
    static let most = 60

    static func number(_ v: Double, _ places: Int = 1) -> String {
        let s = String(format: "%.\(places)f", locale: Locale(identifier: "en_US_POSIX"), v)
        return Double(s) == 0 ? String(format: "%.\(places)f", locale: Locale(identifier: "en_US_POSIX"), 0.0) : s
    }
    static func range(_ b: [Double], _ places: Int = 1) -> String {
        guard b.count == 4 else { return "" }
        return "\(number(b[0], places)),\(number(b[1], places)) → \(number(b[2], places)),\(number(b[3], places)) mm"
    }

    /// `U3, C12, R7 +4 · F.Cu · 14.2,8.1 → 28.5,19.0 mm`; a box with nothing in it is still a place.
    var chip: String {
        let shown = names.prefix(3).joined(separator: ", ")
        let what = names.isEmpty ? (file as NSString).lastPathComponent : names.count > 3 ? shown + " +\(names.count - 3)" : shown
        let on = layers.count > 2 ? layers.prefix(2).joined(separator: ", ") + " +\(layers.count - 2)" : layers.joined(separator: ", ")
        return [what, on, Self.range(box)].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// The lines an agent reads. English and exact: names and numbers, no guess at what is meant.
    var block: String {
        var out = ["[selection: \(kind.rawValue)\(file.isEmpty ? "" : " " + Self.line(file))]"]
        for (name, items) in facts where !items.isEmpty {
            let kept = items.prefix(Self.most).map(Self.line).joined(separator: ", ")
            out.append("\(name): \(kept)\(items.count > Self.most ? " (+\(items.count - Self.most) more)" : "")")
        }
        if !layers.isEmpty { out.append("layers: " + layers.map(Self.line).joined(separator: ", ")) }
        if box.count == 4 { out.append("box: " + Self.range(box, 3)) }
        if facts.allSatisfy({ $0.1.isEmpty }) { out.append("nothing is in the box") }
        if truncated { out.append("(the list is cut: the box holds more)") }
        return out.joined(separator: "\n")
    }
    /// A name from a design file stays on its line and cannot close or open a block.
    static func line(_ s: String) -> String {
        String(s.map { $0.isNewline || $0 == "\t" ? " " : $0 == "[" ? "(" : $0 == "]" ? ")" : $0 }.prefix(200))
    }

    static func join(_ text: String, _ all: [DesignSelection]) -> String {
        guard !all.isEmpty else { return text }
        let words = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return ([words] + all.map(\.block)).filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    /// A new box in the same file takes the last one's place; another file's stands beside it. The most that wait is four, as with pictures.
    static func put(_ s: DesignSelection, in all: [DesignSelection]) -> (kept: [DesignSelection], dropped: [DesignSelection]) {
        var kept = all.filter { !($0.kind == s.kind && $0.file == s.file) }
        kept.append(s)
        if kept.count > 4 { kept.removeFirst(kept.count - 4) }
        return (kept, all.filter { old in !kept.contains(old) })
    }

    static func plot(kind: Kind, file: String, reply r: BoxSelectReply, box: [Double], layers: [String]) -> DesignSelection {
        // power symbols (#PWR01) and other parts without a body last
        let listed = r.refs.isEmpty ? r.symbols : r.refs, parts = listed.filter { !$0.hasPrefix("#") } + listed.filter { $0.hasPrefix("#") }
        var facts: [(String, [String])] = []
        if !r.sheetPath.isEmpty { facts.append(("sheet", [r.sheetPath])) }
        facts += [("refs", r.refs), ("symbols", r.symbols.filter { !r.refs.contains($0) }), ("labels", r.labels), ("nets", r.nets), ("pins", r.pins),
                  ("tracks", r.tracks), ("vias", r.vias)]
        let found = !(parts.isEmpty && r.labels.isEmpty && r.nets.isEmpty && r.pins.isEmpty && r.tracks.isEmpty && r.vias.isEmpty)
        return DesignSelection(kind: kind, file: file, names: parts.isEmpty ? (r.labels.isEmpty ? r.nets : r.labels) : parts, facts: found ? facts : [],
                               layers: layers, box: box, truncated: r.truncated)
    }

    static func mech(file: String, bodies: [String], reply r: MechSelectReply, camera: [Double]) -> DesignSelection {
        var facts: [(String, [String])] = [("mesh bodies", bodies), ("mesh faces", r.faces.map(String.init))]
        if !bodies.isEmpty || !r.faces.isEmpty { facts.append(("camera_pose (model µm to clip, column-major)", camera.map { String(format: "%.6g", locale: Locale(identifier: "en_US_POSIX"), $0) })) }
        return DesignSelection(kind: .mech, file: file, names: bodies, facts: facts, truncated: r.truncated)
    }

    /// SolidCraft Web opens a copy (`bp-active-<time>-<id>-bracket.step`) and names an imported body after it: the file's own name is what an agent knows.
    static func staged(_ s: String) -> String { s.replacingOccurrences(of: #"^bp-active-[0-9]+-[a-z0-9]+-"#, with: "", options: .regularExpression) }
    /// SolidCraft's own selection (`selection.get`), by its persistent names. Nil when it says nothing is selected.
    static func solidcraft(file: String, message: [String: Any]) -> DesignSelection? {
        guard let items = message["items"] as? [[String: Any]], !items.isEmpty else { return nil }
        var names: [String] = [], groups: [(String, [String])] = []
        for it in items {
            let type = it["type"] as? String ?? "item"
            let name = staged(it["name"] as? String ?? ""), body = staged(it["body"] as? String ?? "")
            let index = (it["index"] as? NSNumber)?.intValue
            let own = !name.isEmpty && name != body ? name : index.map { "\(type) \($0)" } ?? (it["id"].map { "\(type) \($0)" } ?? "")
            let label = [body, own].filter { !$0.isEmpty }.joined(separator: "/")
            guard !label.isEmpty else { continue }
            var line = label
            if index != nil, !name.isEmpty, name != body { line += " (index \(index!))" }
            if let path = it["occurrence_path"] as? [Any], !path.isEmpty { line += " (occurrence \(path.map { "\($0)" }.joined(separator: "/")))" }
            names.append(own.isEmpty ? label : own)
            if let i = groups.firstIndex(where: { $0.0 == type }) { groups[i].1.append(line) } else { groups.append((type, [line])) }
        }
        guard !names.isEmpty else { return nil }
        let total = (message["total"] as? NSNumber)?.intValue ?? items.count
        return DesignSelection(kind: .solidcraft, file: file, names: names, facts: groups, truncated: total > items.count)
    }
}

// MARK: what an agent is doing

/// `viewer.agent_activity`: one step of an agent's work on a design, while its turn runs.
struct AgentActivity: Equatable, Identifiable {
    var thread: String, label: String, phase: String, summary: String
    var kind: String, path: String
    var refs: [String], nets: [String], bodies: [String]
    /// x0 y0 x1 y1, design mm; empty when the step has no place.
    var focus: [Double]
    var updated: Int64
    /// How long it shows, counted from when it came (the hub's clock and the phone's need not agree).
    var ttl: TimeInterval
    var id: String { thread }

    init?(_ o: [String: Any], thread outer: String = "") {
        func s(_ k: String) -> String { o[k] as? String ?? "" }
        func list(_ k: String) -> [String] { ((o[k] as? [Any]) ?? []).compactMap { $0 as? String }.filter { !$0.isEmpty } }
        thread = s("thread_id").isEmpty ? outer : s("thread_id")
        guard !thread.isEmpty else { return nil }
        label = s("label"); phase = s("phase"); summary = s("summary"); path = s("path")
        refs = list("target_refs"); nets = list("target_nets"); bodies = list("target_faces_or_bodies")
        let box = ((o["focus_bbox_mm"] as? [Any]) ?? []).compactMap { ($0 as? NSNumber)?.doubleValue }
        focus = box.count == 4 && box.allSatisfy(\.isFinite) ? [min(box[0], box[2]), min(box[1], box[3]), max(box[0], box[2]), max(box[1], box[3])] : []
        updated = (o["updated_at"] as? NSNumber)?.int64Value ?? 0
        ttl = min(max(((o["ttl_ms"] as? NSNumber)?.doubleValue ?? 6000) / 1000, 0.5), 120)
        let named = s("kind")
        let e = (path as NSString).pathExtension.lowercased()
        kind = ["board", "schematic", "mech"].contains(named) ? named : e == "kicad_pcb" ? "board" : e == "kicad_sch" ? "schematic" : path.isEmpty ? "" : "mech"
    }

    var over: Bool { ["done", "idle", "end"].contains(phase) }
    /// The viewer's tab it belongs to.
    var tab: String { kind == "schematic" ? "Schematic" : kind == "mech" ? "Mech" : kind == "board" ? "Board" : "" }

    /// The step's catalog key for its phase; the summary beside it is the hub's.
    var phaseKey: String {
        switch phase {
        case "inspect", "select": "viewer.live.inspect"
        case "move": "viewer.live.move"
        case "route": "viewer.live.route"
        default: "viewer.live.edit"
        }
    }

    /// The verbs the hub's line can open with, and their keys.
    static let verbs = ["Moving": "viewer.live.move", "Routing": "viewer.live.route", "Editing": "viewer.live.edit", "Inspecting": "viewer.live.inspect", "Selecting": "viewer.live.inspect"]

    /// Whether it is about the file on show. A step that names no file is shown only beside its own thread.
    func concerns(kind k: String, file: String, root: String, thread t: String) -> Bool {
        guard kind == k || kind.isEmpty else { return false }
        guard !path.isEmpty, !file.isEmpty else { return thread == t }
        func clean(_ p: String) -> String {
            var q = p.replacingOccurrences(of: "\\", with: "/")
            let r = root.replacingOccurrences(of: "\\", with: "/")
            if !r.isEmpty, q.hasPrefix(r + "/") { q = String(q.dropFirst(r.count + 1)) }
            while q.hasPrefix("./") { q = String(q.dropFirst(2)) }
            return q
        }
        return clean(path) == clean(file)
    }
}

/// The steps on show, one a thread: a later one replaces it, `done` or its time ends it.
struct AgentActivities {
    private var held: [String: (step: AgentActivity, until: TimeInterval)] = [:]

    mutating func put(_ a: AgentActivity, now: TimeInterval) {
        if let old = held[a.thread], a.updated > 0, a.updated < old.step.updated { return }
        if a.over { held[a.thread] = nil } else { held[a.thread] = (a, now + a.ttl) }
    }
    mutating func prune(now: TimeInterval) { held = held.filter { $0.value.until > now } }
    mutating func clear() { held = [:] }
    /// When the next one ends.
    var next: TimeInterval? { held.values.map(\.until).min() }
    /// The newest first; the thread's id settles a tie, so the order does not flicker.
    var all: [AgentActivity] { held.values.map(\.step).sorted { $0.updated != $1.updated ? $0.updated > $1.updated : $0.thread < $1.thread } }
}

// MARK: following

/// Whether the view goes along with the agent. A finger on the plot always wins: it pauses until the person asks for it back.
struct FollowState: Equatable {
    var on: Bool
    var paused = false
    var moves: Bool { on && !paused }
    mutating func touched() { if on { paused = true } }
    mutating func toggle() { on.toggle(); paused = false }
    mutating func recenter() { on = true; paused = false }
}

enum FollowCamera {
    /// A filled piece over much of the plot (a copper pour): lit, it would hide what was meant. A track is a stroke, however far it goes.
    static func swamps(_ piece: SIMD4<Float>, filled: Bool, of plot: [Float]) -> Bool {
        guard filled, plot.count == 4 else { return false }
        return (piece.z - piece.x) * (piece.w - piece.y) > abs((plot[2] - plot[0]) * (plot[3] - plot[1])) * 0.25
    }

    /// Around a small part the view keeps this much of the board (µm).
    static let least: Float = 24_000

    /// Where the view should look for `box` (µm); nil when it is in sight already at a size one can read, so a run of steps in one place does not shake it.
    static func target(_ box: SIMD4<Float>, seen: SIMD4<Float>, always: Bool = false) -> SIMD4<Float>? {
        guard box.x.isFinite, box.y.isFinite, box.z.isFinite, box.w.isFinite, box.z >= box.x, box.w >= box.y else { return nil }
        let w = seen.z - seen.x, h = seen.w - seen.y
        guard w > 0, h > 0 else { return nil }
        let inset = SIMD2(w, h) * 0.1
        let inside = box.x >= seen.x + inset.x && box.y >= seen.y + inset.y && box.z <= seen.z - inset.x && box.w <= seen.w - inset.y
        let size = max(max(box.z - box.x, box.w - box.y), least)
        if !always && inside && min(w, h) < size * 6 { return nil }
        let c = SIMD2(box.x + box.z, box.y + box.w) / 2
        let half = SIMD2(max(box.z - box.x, least), max(box.w - box.y, least)) / 2
        return SIMD4(c.x - half.x, c.y - half.y, c.x + half.x, c.y + half.y)
    }

    /// Exponential zoom, straight pan of what is in the middle: the view of `t` (0 to 1) of the way from one to the other.
    static func between(_ a: (scale: Float, off: SIMD2<Float>), _ b: (scale: Float, off: SIMD2<Float>), size: SIMD2<Float>, _ t: Float) -> (scale: Float, off: SIMD2<Float>) {
        guard t < 1, a.scale > 0, b.scale > 0 else { return b }
        let e = 1 - pow(1 - max(t, 0), 3)
        let scale = a.scale * pow(b.scale / a.scale, e)
        let ca = (size / 2 - a.off) / a.scale, cb = (size / 2 - b.off) / b.scale
        return (scale, size / 2 - (ca + (cb - ca) * e) * scale)
    }
}

// MARK: a model on the screen

enum ModelView {
    /// A point of the model on the screen, by the view's own model-to-clip matrix; nil behind the eye.
    static func point(_ p: SIMD3<Float>, _ m: float4x4, _ size: CGSize) -> CGPoint? {
        let q = m * SIMD4(p.x, p.y, p.z, 1)
        guard q.w > 1e-6 else { return nil }
        return CGPoint(x: CGFloat((q.x / q.w + 1) / 2) * size.width, y: CGFloat((1 - q.y / q.w) / 2) * size.height)
    }
    /// The twelve edges of a box, each from and to a corner.
    static func edges(_ b: [Float]) -> [(SIMD3<Float>, SIMD3<Float>)] {
        guard b.count == 6 else { return [] }
        let c = (0..<8).map { i in SIMD3(b[i & 1 == 0 ? 0 : 3], b[i & 2 == 0 ? 1 : 4], b[i & 4 == 0 ? 2 : 5]) }
        return [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)].map { (c[$0.0], c[$0.1]) }
    }
    /// A rectangle of the screen as the clip space has it: x0 y0 x1 y1 in -1...1, Y up.
    static func ndc(_ r: CGRect, _ size: CGSize) -> [Double] {
        guard size.width > 0, size.height > 0 else { return [] }
        let x = { (v: CGFloat) in Double(min(max(v / size.width * 2 - 1, -1), 1)) }, y = { (v: CGFloat) in Double(min(max(1 - v / size.height * 2, -1), 1)) }
        return [x(r.minX), y(r.maxY), x(r.maxX), y(r.minY)]
    }
    static func columns(_ m: float4x4) -> [Double] {
        let cols: [SIMD4<Float>] = [m.columns.0, m.columns.1, m.columns.2, m.columns.3]
        var out: [Double] = []
        out.reserveCapacity(16)
        for c in cols {
            out.append(Double(c.x)); out.append(Double(c.y)); out.append(Double(c.z)); out.append(Double(c.w))
        }
        return out
    }
    /// The box round a body's vertices (`x y z nx ny nz` each); empty for none.
    static func bounds(_ verts: [Float], from: Int, count: Int) -> [Float] {
        guard count > 0, from >= 0, (from + count) * 6 <= verts.count else { return [] }
        var lo = SIMD3<Float>(repeating: .greatestFiniteMagnitude), hi = -lo
        verts.withUnsafeBufferPointer { v in
            for i in from..<(from + count) {
                let p = SIMD3(v[i * 6], v[i * 6 + 1], v[i * 6 + 2])
                lo = simd_min(lo, p); hi = simd_max(hi, p)
            }
        }
        return [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
    }
    /// A dragged rectangle, or nil for one too small to be meant (a tap that slipped).
    static func dragged(_ a: CGPoint, _ b: CGPoint, in size: CGSize) -> CGRect? {
        let r = CGRect(x: min(a.x, b.x), y: min(a.y, b.y), width: abs(a.x - b.x), height: abs(a.y - b.y)).intersection(CGRect(origin: .zero, size: size))
        return r.isNull || r.width < 8 || r.height < 8 ? nil : r
    }
    /// What the picture of a selection shows: the marquee with room round it, never a sliver.
    static func crop(_ r: CGRect, in size: CGSize, margin: CGFloat = 28, least: CGFloat = 220) -> CGRect {
        let w = min(max(r.width + 2 * margin, least), size.width), h = min(max(r.height + 2 * margin, least), size.height)
        return CGRect(x: min(max(r.midX - w / 2, 0), size.width - w), y: min(max(r.midY - h / 2, 0), size.height - h), width: w, height: h).integral
            .intersection(CGRect(origin: .zero, size: size))
    }
}
