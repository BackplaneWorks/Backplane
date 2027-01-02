import Foundation

// Block grammar shared by the transcript and the streaming reply tests.
indirect enum DMdBlock: Equatable {
    case p(String), h(Int, String)
    /// task: -1 not a to-do, 0 open, 1 done
    case li(depth: Int, marker: String, task: Int, text: String)
    case code(lang: String, text: String), quote([DMdBlock])
    /// aligns: 0 left, 1 centre, 2 right
    case table(head: [String], aligns: [Int], rows: [[String]])
    case image(alt: String, url: String)
    case rule
}

private func rx(_ p: String) -> NSRegularExpression { try! NSRegularExpression(pattern: p) }
private let reHead = rx("^(#{1,6})\\s+(.*?)(\\s+#+)?$")
private let reRule = rx("^([-*_])(\\s*\\1){2,}$")
private let reItem = rx("^(\\s*)([-*+]|\\d{1,9}[.)])\\s+(.*)$")
private let reTask = rx("^\\[([ xX])\\]\\s+(.*)$")
private let reSep = rx("^\\|?\\s*:?-+:?\\s*(\\|\\s*:?-+:?\\s*)*\\|?$")
private let reImg = rx("^!\\[([^\\]]*)\\]\\(\\s*<?([^)\\s>]+)>?(\\s+\"[^\"]*\")?\\s*\\)$")

private extension String {
    func groups(_ r: NSRegularExpression) -> [String]? {
        let ns = self as NSString
        guard let m = r.firstMatch(in: self, range: NSRange(location: 0, length: ns.length)) else { return nil }
        return (0..<m.numberOfRanges).map { m.range(at: $0).location == NSNotFound ? "" : ns.substring(with: m.range(at: $0)) }
    }
    func matches(_ r: NSRegularExpression) -> Bool { groups(r) != nil }
    var trimmed: String { trimmingCharacters(in: .whitespaces) }
}

private func isFence(_ t: String) -> Bool { t.hasPrefix("```") || t.hasPrefix("~~~") }
private func indentOf(_ l: String) -> Int { var n = 0; for c in l { if c == " " { n += 1 } else if c == "\t" { n += 4 } else { break } }; return n }
private func startsBlock(_ l: String, _ next: String?) -> Bool {
    let t = l.trimmed
    if t.isEmpty || isFence(t) || t.matches(reHead) || t.matches(reRule) || l.matches(reItem) || t.hasPrefix(">") || t.matches(reImg) { return true }
    if t.contains("|"), let n = next, n.trimmed.matches(reSep), n.contains("-") { return true }
    return false
}

func dSplitCells(_ row: String) -> [String] {
    var t = row.trimmed; if t.hasPrefix("|") { t.removeFirst() }; if t.hasSuffix("|") && !t.hasSuffix("\\|") { t.removeLast() }
    // Most rows need neither escape handling nor a Character buffer.
    if !t.contains("\\"), !t.contains("`") {
        return t.split(separator: "|", omittingEmptySubsequences: false).map { String($0).trimmed }
    }
    var out: [String] = []; var b = ""; var tick = false; let cs = Array(t); var i = 0
    while i < cs.count {
        let c = cs[i]
        if c == "\\", i + 1 < cs.count, cs[i + 1] == "|" { b.append("|"); i += 2; continue }
        if c == "`" { tick.toggle() }
        if c == "|" && !tick { out.append(b.trimmed); b = "" } else { b.append(c) }
        i += 1
    }
    out.append(b.trimmed); return out
}

func parseBlocks(_ lines: [String]) -> [DMdBlock] {
    var out: [DMdBlock] = []; var i = 0
    while i < lines.count {
        let l = lines[i]; let t = l.trimmed
        if t.isEmpty { i += 1; continue }
        if isFence(t) {
            let mark = String(t.prefix(3)); let lang = String(t.dropFirst(3)).trimmed.split(whereSeparator: { $0 == " " }).first.map(String.init) ?? ""
            let ind = indentOf(l); var b: [String] = []; i += 1
            while i < lines.count, !lines[i].trimmed.hasPrefix(mark) { var s = Substring(lines[i]); var k = 0; while k < ind, s.first == " " { s.removeFirst(); k += 1 }; b.append(String(s)); i += 1 }
            i += 1; out.append(.code(lang: lang, text: b.joined(separator: "\n"))); continue
        }
        if let h = t.groups(reHead) { out.append(.h(h[1].count, h[2])); i += 1; continue }
        if t.matches(reRule) { out.append(.rule); i += 1; continue }
        if t.hasPrefix(">") {
            var q: [String] = []
            while i < lines.count, lines[i].trimmed.hasPrefix(">") { var s = lines[i].trimmed; s.removeFirst(); if s.hasPrefix(" ") { s.removeFirst() }; q.append(s); i += 1 }
            out.append(.quote(parseBlocks(q))); continue
        }
        if let m = l.groups(reItem) {
            var body = m[3]; var task = -1
            if let k = body.groups(reTask) { task = k[1] == " " ? 0 : 1; body = k[2] }
            let mk = m[2]; let depth = min(indentOf(l) / 2, 6); let base = indentOf(l); i += 1
            var text = body
            while i < lines.count, !lines[i].trimmed.isEmpty, indentOf(lines[i]) >= base + 2, !lines[i].matches(reItem), !isFence(lines[i].trimmed) { text += "\n" + lines[i].trimmed; i += 1 }
            out.append(.li(depth: depth, marker: mk.first!.isNumber ? mk : "•", task: task, text: text)); continue
        }
        if t.contains("|"), i + 1 < lines.count, lines[i + 1].trimmed.matches(reSep), lines[i + 1].contains("-") {
            let head = dSplitCells(t)
            let aligns = dSplitCells(lines[i + 1]).map { c in c.hasPrefix(":") && c.hasSuffix(":") ? 1 : c.hasSuffix(":") ? 2 : 0 }
            i += 2; var rows: [[String]] = []
            while i < lines.count, !lines[i].trimmed.isEmpty, lines[i].contains("|") { rows.append(dSplitCells(lines[i])); i += 1 }
            out.append(.table(head: head, aligns: aligns, rows: rows)); continue
        }
        if let m = t.groups(reImg) { out.append(.image(alt: m[1], url: dInlineImageRoute(m[2]) ?? m[2])); i += 1; continue }
        var para = [l.trimmingCharacters(in: CharacterSet(charactersIn: " \t"))]; i += 1
        while i < lines.count, !startsBlock(lines[i], i + 1 < lines.count ? lines[i + 1] : nil) { para.append(lines[i]); i += 1 }
        let joined = para.joined(separator: "\n")
        let parts = joined.contains("![") ? dSplitInlineHubImages(joined) : []
        if parts.contains(where: \.isImage) {
            for part in parts {
                if part.isImage { out.append(.image(alt: part.alt, url: part.value)) }
                else { out.append(.p(part.value)) }
            }
        } else {
            out.append(.p(joined))
        }
    }
    return out
}

enum ConversationMarkdown {
    // Keep long listings and generated data compact when opening history.
    static func wrapInitially(_ text: String) -> Bool {
        text.utf8.count <= 640 && text.utf8.filter { $0 == 10 }.count < 8
    }

    // Leave room for numeric columns next to longer descriptions on a phone.
    static func columnWidth(columns: Int, compact: Bool, size: CGFloat) -> CGFloat {
        guard compact, columns >= 4 else { return 240 }
        return min(240, max(132, 9 * size))
    }
}
