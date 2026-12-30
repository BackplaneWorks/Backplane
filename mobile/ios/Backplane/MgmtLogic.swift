import Foundation

// The BOM and Checks panels beside the phone's board and schematic (docs/MANAGEMENT.md, feature `mgmt`): how a row's words are made from the
// hub's `mgmt.bom.*` and `mgmt.checks.*` info. The rules are the hub's; this only shortens for a narrow screen, the same way Android's `Mgmt`
// (DataMgmt.kt) does. Pure: no UI, no socket. Views: DataMgmt.swift.
enum Mgmt {
    struct BomValues {
        var mpn: String
        var dnp: Bool
        mutating func accepted(_ field: String, value: String) {
            if field == "mpn" { mpn = value }
            if field == "dnp" { dnp = value == "yes" }
        }
    }

    /// The panels this app draws (one the hub has that the phone has no view for stays on the desktop).
    static let drawn: Set<String> = ["bom", "checks", "plan"]

    /// "C2, C4, C37 +1": the references that fit in `max` characters, then how many more.
    static func refsFit(_ refs: [String], max: Int) -> String {
        let all = refs.joined(separator: ", "); if all.count <= max { return all }
        var out = ""
        for (i, r) in refs.enumerated() {
            let next = out.isEmpty ? r : "\(out), \(r)"
            if next.count + " +\(refs.count - i - 1)".count > max { return out.isEmpty ? "\(refs[0]) +\(refs.count - 1)" : "\(out) +\(refs.count - i)" }
            out = next
        }
        return out
    }
    /// 1060770 as "1.1M", 12400 as "12k".
    static func abbrev(_ n: Int) -> String {
        if n < 0 { return "?" }; if n < 1000 { return String(n) }
        func f(_ v: Double, _ u: String) -> String { v < 10 ? fixed(v, 1).replacingOccurrences(of: ".0", with: "") + u : fixed(v, 0) + u }
        return n < 1_000_000 ? f(Double(n) / 1000, "k") : f(Double(n) / 1e6, "M")
    }
    /// $1.20, $0.50, $0.0029
    static func money(_ v: Double) -> String {
        if v >= 1 { return "$" + fixed(v, 2) }
        var t = fixed(v, 4); while t.hasSuffix("0") { t.removeLast() }
        let decimals = t.split(separator: ".", omittingEmptySubsequences: false).dropFirst().first?.count ?? 0
        return decimals < 2 ? "$" + fixed(v, 2) : "$" + t
    }
    /// The catalogs' numbers are the same in every language here (a price, a count): a point, no grouping.
    private static func fixed(_ v: Double, _ places: Int) -> String { String(format: "%.\(places)f", locale: Locale(identifier: "en_US_POSIX"), v) }

    private static let sizes: Set<String> = ["0201", "0402", "0603", "0805", "1206", "1210", "1812", "2010", "2512"]
    private static let families: Set<String> = ["QFN", "DFN", "SOT", "SOIC", "SOP", "SSOP", "TSSOP", "MSOP", "QFP", "LQFP", "TQFP", "BGA", "WLCSP", "SOD", "TO", "SON", "LGA"]
    /// A footprint's package ("C_0402_1005Metric" → 0402, "QFN-48-1EP_6x6mm" → QFN-48), else its name without the library.
    static func pkg(_ fp: String) -> String {
        let n = fp.range(of: ":").map { String(fp[$0.upperBound...]) } ?? fp
        let words = n.components(separatedBy: "_")
        if let s = words.first(where: { sizes.contains($0) }) { return s }
        let head = words.first ?? ""
        let fam = String(head.prefix { $0.isLetter }).uppercased()
        if families.contains(fam) {
            let p = head.components(separatedBy: "-")
            return p.count >= 2 && p[1].allSatisfy({ $0.isNumber }) ? "\(p[0])-\(p[1])" : p[0]
        }
        // not a package people name: its first two words ("C_Disc", "D_DO-35", "R_Axial"), the rest is on the desktop
        return words.prefix(2).joined(separator: "_")
    }

    /// A line's stock: what it is ("ok", "low", "out", "checking", "unknown"), the count in short, and its tone. nil with nothing to look up.
    struct Stock: Equatable { var kind: String; var n: String; var tone: String }
    static func stock(status: String, count: Int) -> Stock? {
        switch status {
        case "": return nil
        case "checking": return Stock(kind: "checking", n: "…", tone: "faint")
        case "unknown": return Stock(kind: "unknown", n: "?", tone: "faint")
        case "out": return Stock(kind: "out", n: abbrev(max(count, 0)), tone: "bad")
        case "low": return Stock(kind: "low", n: abbrev(count), tone: "warn")
        default: return Stock(kind: "ok", n: abbrev(count), tone: "ok")
        }
    }

    /// The references of a finding's names ("GND · SW3.1 · R4"): parts, and the part of a pin.
    static func findingRefs(_ names: String) -> [String] {
        var out: [String] = []
        for w in names.components(separatedBy: "·") {
            let t = w.trimmingCharacters(in: .whitespaces)
            let r = t.range(of: ".").map { String(t[..<$0.lowerBound]) } ?? t
            if r.range(of: "^[A-Z#]{1,6}[0-9]{1,6}[A-Z]?$", options: .regularExpression) != nil, !out.contains(r) { out.append(r) }
        }
        return out
    }

    /// The filter of the BOM: every word typed is in the line's references, value, footprint, MPN or the fab's number; "dnp" finds the parts not placed.
    static func matches(_ q: String, refs: [String], value: String, footprint: String, mpn: String, fab: String, dnp: Bool) -> Bool {
        let words = q.lowercased().split(whereSeparator: { $0.isWhitespace })
        if words.isEmpty { return true }
        let hay = [refs.joined(separator: " "), value, footprint, mpn, fab].joined(separator: " ").lowercased()
        return words.allSatisfy { ($0 == "dnp" && dnp) || hay.contains($0) }
    }
    /// A finding's tone from the hub's severity.
    static func tone(severity: String) -> String { severity == "error" ? "bad" : severity == "warning" ? "warn" : "faint" }
    /// What an edit's answer says, as a catalog key: put back, nothing changed, changed in the open KiCad (undo there, or save there), or saved in the file.
    static func editSaid(undo: Bool, changed: Int, via: String, undoIn: String) -> String {
        if undo { return "gpui.mgmt.bom.putback" }
        if changed == 0 { return "gpui.mgmt.bom.nochange" }
        if via == "kicad" { return undoIn == "kicad" ? "gpui.mgmt.bom.inkicad" : "gpui.mgmt.bom.inkicad.save" }
        return "gpui.mgmt.bom.saved.file"
    }
    /// A tab's badge: "99+" past two digits.
    static func badge(_ n: Int) -> String { n > 99 ? "99+" : String(n) }
}
