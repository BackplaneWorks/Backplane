import Foundation

// A personal widget as the hub stores it (native/host/src/push/widgets.rs): a tree of known blocks, and the data its `{{path}}`s read. This file only reads and
// resolves it (no drawing, so it is tested on its own); BlueprintView draws it. A block or key this version does not know is skipped, never a crash: a newer hub may send one.
enum JSONValue: Codable, Hashable {
    case null, bool(Bool), number(Double), string(String), array([JSONValue]), object([String: JSONValue])
    init(from d: Decoder) throws {
        let c = try d.singleValueContainer()
        if c.decodeNil() { self = .null } else if let b = try? c.decode(Bool.self) { self = .bool(b) } else if let n = try? c.decode(Double.self) { self = .number(n) }
        else if let s = try? c.decode(String.self) { self = .string(s) } else if let a = try? c.decode([JSONValue].self) { self = .array(a) }
        else { self = .object(try c.decode([String: JSONValue].self)) }
    }
    func encode(to e: Encoder) throws {
        var c = e.singleValueContainer()
        switch self { case .null: try c.encodeNil(); case .bool(let b): try c.encode(b); case .number(let n): try c.encode(n); case .string(let s): try c.encode(s); case .array(let a): try c.encode(a); case .object(let o): try c.encode(o) }
    }
    subscript(_ k: String) -> JSONValue {
        switch self {
        case .object(let o): o[k] ?? .null
        case .array(let a): Int(k).flatMap { a.indices.contains($0) ? a[$0] : nil } ?? .null
        default: .null
        }
    }
    subscript(path p: String) -> JSONValue { p.split(separator: ".").reduce(self) { $0[String($1)] } }
    var list: [JSONValue] { if case .array(let a) = self { a } else { [] } }
    var isNull: Bool { self == .null }
    var truthy: Bool {
        switch self { case .null: false; case .bool(let b): b; case .number(let n): n != 0; case .string(let s): !s.isEmpty && s != "false" && s != "0"; case .array(let a): !a.isEmpty; case .object(let o): !o.isEmpty }
    }
    var number: Double? { switch self { case .number(let n): n; case .string(let s): Double(s); case .bool(let b): b ? 1 : 0; default: nil } }
    var text: String {
        switch self {
        case .null: ""
        case .bool(let b): b ? "true" : "false"
        case .number(let n): n == n.rounded() && abs(n) < 1e15 ? String(Int(n)) : String(format: "%.4g", n)
        case .string(let s): s
        case .array(let a): a.map(\.text).joined(separator: ", ")
        case .object: ""
        }
    }
    static func parse<T: Encodable>(_ v: T) -> JSONValue { (try? JSONEncoder().encode(v)).flatMap { try? JSONDecoder().decode(JSONValue.self, from: $0) } ?? .null }
}

struct WidgetRequest {
    let words: String
    func remaining(_ current: String) -> String { words == current ? "" : current }
}

/// One stored widget.
struct HubWidget: Codable, Hashable, Identifiable {
    var id = "", title = "", how = "", by = ""
    var isPrivate = false
    var updated = 0
    var blueprint: JSONValue = .null
    var data: JSONValue = .null
    enum CodingKeys: String, CodingKey { case id, title, how, by, updated, blueprint, data; case isPrivate = "private" }
    init(id: String, title: String, blueprint: JSONValue = .null, data: JSONValue = .null) { self.id = id; self.title = title; self.blueprint = blueprint; self.data = data }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.word(.id); title = c.word(.title); how = c.word(.how); by = c.word(.by); updated = c.number(.updated)
        isPrivate = ((try? c.decodeIfPresent(Bool.self, forKey: .isPrivate)) ?? nil) ?? false
        blueprint = ((try? c.decodeIfPresent(JSONValue.self, forKey: .blueprint)) ?? nil) ?? .null; data = ((try? c.decodeIfPresent(JSONValue.self, forKey: .data)) ?? nil) ?? .null
    }
}

enum WidgetSize: String, CaseIterable { case small, medium, large, rectangular, circular }

struct WidgetEditDraft {
    var text = ""
    var error = ""
    var busy = false

    mutating func finish(_ refusal: String?) -> Bool {
        busy = false
        error = refusal ?? ""
        return refusal == nil
    }
}

/// What `{{path}}` reads: the widget's own data, and `glance` for the live picture.
struct WidgetScope {
    var data: JSONValue
    var glance: JSONValue = .null
    func value(_ path: String) -> JSONValue {
        let p = path.trimmingCharacters(in: .whitespaces)
        return p.hasPrefix("glance.") ? glance[path: String(p.dropFirst(7))] : data[path: p]
    }
    /// A value with its bindings filled. A text that is one binding alone keeps the data's own type (a number, a list).
    func fill(_ v: JSONValue) -> JSONValue {
        guard case .string(let s) = v, s.contains("{{") else { return v }
        if s.hasPrefix("{{"), s.hasSuffix("}}"), s.dropFirst(2).range(of: "{{") == nil { return value(String(s.dropFirst(2).dropLast(2))) }
        var out = "", rest = Substring(s)
        while let a = rest.range(of: "{{"), let b = rest[a.upperBound...].range(of: "}}") {
            out += rest[..<a.lowerBound] + value(String(rest[a.upperBound..<b.lowerBound])).text
            rest = rest[b.upperBound...]
        }
        return .string(out + rest)
    }
}

/// One block, resolved: its kind and its filled properties.
struct WidgetNode: Hashable, Identifiable {
    var id: String   // its place in the tree
    var type: String
    var props: [String: JSONValue]
    var children: [WidgetNode]

    static let known: Set<String> = ["vstack", "hstack", "zstack", "text", "metric", "kpi", "progress", "gauge", "sparkline", "bar_chart", "checklist", "list", "badge", "icon", "timer", "countdown", "divider", "spacer", "button", "asks", "threads"]
    static let maxDepth = 8

    static func resolve(_ v: JSONValue, _ scope: WidgetScope, at id: String = "0", depth: Int = 1) -> WidgetNode? {
        guard case .object(let o) = v, depth <= maxDepth + 1 else { return nil }
        let type = o["type"]?.text ?? ""
        guard known.contains(type) else { return nil }
        if let cond = o["if"], !scope.fill(cond).truthy { return nil }
        var props: [String: JSONValue] = [:]
        for (k, x) in o where k != "children" && k != "type" && k != "if" {
            if k == "action", case .object(let a) = x { props[k] = .object(a.mapValues(scope.fill)) }
            else if k == "items", case .array(let a) = scope.fill(x) { props[k] = .array(a.map { if case .object(let r) = $0 { .object(r.mapValues(scope.fill)) } else { $0 } }) }
            else { props[k] = scope.fill(x) }
        }
        if type == "checklist", let k = o["key"]?.text, !k.isEmpty { props["items"] = scope.data[k] }
        // a row given as plain words is a row with that text
        if case .array(let a)? = props["items"] { props["items"] = .array(a.map { if case .string(let s) = $0 { .object(["text": .string(s)]) } else { $0 } }) }
        let kids = (o["children"]?.list ?? []).enumerated().compactMap { resolve($1, scope, at: "\(id).\($0)", depth: depth + 1) }
        return WidgetNode(id: id, type: type, props: props, children: kids)
    }
    func text(_ k: String) -> String { props[k]?.text ?? "" }
    func number(_ k: String) -> Double? { props[k]?.number }
    func int(_ k: String, _ or: Int) -> Int { number(k).flatMap { $0.isFinite && abs($0) < 1e9 ? Int($0) : nil } ?? or }
    /// The numbers of a chart: only finite ones.
    var series: [Double] { (props["values"]?.list ?? []).compactMap(\.number).filter(\.isFinite) }
    /// How full a bar is, 0 to 1.
    var fraction: Double { let m = number("max") ?? 1; guard let v = number("value"), m > 0, v.isFinite else { return 0 }; return min(1, max(0, v / m)) }
}

extension HubWidget {
    /// The tree for a size: that size's own, else a smaller sensible one, else the body.
    func root(_ size: WidgetSize, glance: Glance?) -> WidgetNode? {
        let order: [String] = switch size {
        case .small: ["small", "body"]
        case .medium: ["medium", "body"]
        case .large: ["large", "body"]
        case .rectangular: ["rectangular", "small", "body"]
        case .circular: ["circular"]
        }
        let scope = WidgetScope(data: data, glance: glance.map(JSONValue.parse) ?? .null)
        return order.lazy.map { blueprint[$0] }.first { !$0.isNull }.flatMap { WidgetNode.resolve($0, scope) }
    }
    func inline(glance: Glance?) -> String {
        let t = WidgetScope(data: data, glance: glance.map(JSONValue.parse) ?? .null).fill(blueprint["inline"]).text
        return t.isEmpty ? title : t
    }
    /// The first number the tree shows, for a circle that has no tree of its own.
    var headline: (value: String, label: String)? {
        func find(_ n: WidgetNode) -> (String, String)? {
            if n.type == "metric" || n.type == "kpi" { return (n.text("value"), n.text("label")) }
            return n.children.lazy.compactMap(find).first
        }
        return root(.small, glance: nil).flatMap(find)
    }
}
