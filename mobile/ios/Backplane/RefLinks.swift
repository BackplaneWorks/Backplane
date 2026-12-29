import Foundation

// A Backplane reference in a message (`t1798070661-…`, `backplane://thread/…`) is shown by the name the hub gives it (an entry's `links`,
// docs/links.md), never by its id. Foundation only (Tests/RefLinksTests.swift); the Android app's RefLinks.kt is the same rules, and
// web/src/ref-links.ts the web's.

/// What the hub calls one reference: `ref` the address as the message gives it, `text` `%Project · Title`, `open` what a tap opens when it is not `ref`.
struct DNamedLink: Codable, Equatable, Hashable {
    var ref: String
    var kind = ""
    var text: String
    var project = ""
    var state = ""
    var open = ""
    init(ref: String, kind: String, text: String, project: String = "", state: String = "", open: String = "") {
        self.ref = ref; self.kind = kind; self.text = text; self.project = project; self.state = state; self.open = open
    }
    enum CodingKeys: String, CodingKey { case ref, kind, text, project, state, open }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func s(_ k: CodingKeys) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
        ref = s(.ref); kind = s(.kind); text = s(.text); project = s(.project); state = s(.state); open = s(.open)
    }
}

/// The words for a reference the hub has no name for: (kind, known to be missing, on another machine).
typealias DRefWords = (String, Bool, Bool) -> String

private func rx(_ p: String, _ o: NSRegularExpression.Options = []) -> NSRegularExpression { try! NSRegularExpression(pattern: p, options: o) }
private let uriP = "backplane://[a-z]+[/?][^\\s<>()\"'`\\]]+"
private let bareP = "(?<![A-Za-z0-9_/~.-])(?:[A-Za-z0-9._-]+~)?[tr]\\d{10,}-\\d+(?![A-Za-z0-9_-])"
private let reMd = rx("\\\\.|(`+)(.+?)\\1(?!`)|(!?)\\[((?:[^\\[\\]\\\\]|\\\\.)*)\\]\\(\\s*<?([^)\\s>]+)>?(?:\\s+\"[^\"]*\")?\\s*\\)|(\(uriP))|(\(bareP))")
private let rePlain = rx("(\(uriP))|(\(bareP))")
private let reWhole = rx("^(?:[A-Za-z0-9._-]+~)?([tbpr])\\d{10,}-\\d+$")
private let reNamed = rx("^backplane://(thread|project|room|bot)/[^/?#]+(?:[?#].*)?$")
private let reOpen = rx("^backplane://open\\?thread=([^&#]+)$")
private let rePending = rx("^pending(?::\\s*|$)", .caseInsensitive)

private func group(_ r: NSRegularExpression, _ s: String, _ n: Int) -> String? {
    guard let m = r.firstMatch(in: s, range: NSRange(location: 0, length: (s as NSString).length)), m.range(at: n).location != NSNotFound else { return nil }
    return (s as NSString).substring(with: m.range(at: n))
}

/// The address of a reference that is shown by name, from the word it is written as; nil for anything else.
func dRefURI(_ word: String) -> String? {
    let w = word.trimmingCharacters(in: .whitespacesAndNewlines)
    if let id = group(reOpen, w, 1) { return "backplane://thread/" + id }
    if group(reNamed, w, 0) != nil { return w }
    switch group(reWhole, w, 1) { case "t": return "backplane://thread/" + w; case "r": return "backplane://room/" + w; default: return nil }
}
func dRefKind(_ uri: String) -> String { group(reNamed, uri, 1) ?? "" }

private func head(_ s: String, _ marks: String) -> String { String(s.prefix { !marks.contains($0) }) }
private func find(_ uri: String, _ links: [DNamedLink]) -> DNamedLink? { let k = head(uri, "#?"); return links.first { $0.ref == k } }
private func target(_ uri: String, _ l: DNamedLink?) -> String {
    guard let l, !l.open.isEmpty else { return uri }
    return l.open + (uri.firstIndex(of: "#").map { String(uri[$0...]) } ?? "")
}
private func said(_ uri: String, _ label: String, _ link: DNamedLink?, _ words: DRefWords) -> String {
    let own = label.replacingOccurrences(of: "`", with: "").replacingOccurrences(of: "**", with: "").trimmingCharacters(in: .whitespacesAndNewlines)
    if !own.isEmpty, !own.hasPrefix("backplane://"), group(reWhole, own, 0) == nil {
        guard let link, link.kind == "thread", !link.project.isEmpty, !own.hasPrefix("%"), own.range(of: link.project, options: .caseInsensitive) == nil else { return own }
        return "%\(link.project) · \(own)"
    }
    guard let link, link.state != "missing" else { return words(dRefKind(uri), link != nil, head(uri, "#").contains("~")) }
    return link.text
}
private func esc(_ s: String) -> String { var o = ""; for c in s { if "\\`*_[]~|<>!".contains(c) { o.append("\\") }; o.append(c) }; return o }
private func trimmed(_ s: String, _ marks: String) -> String { var s = s; while let l = s.last, marks.contains(l) { s.removeLast() }; return s }

/// `text` (Markdown) with each reference as a link that says its name, and a picture of `images` named in it as its words: the picture is drawn by itself.
func dNameLinks(_ text: String, links: [DNamedLink], images: [String] = [], words: DRefWords) -> String {
    if !text.contains("backplane://"), images.isEmpty, group(rePlain, text, 0) == nil { return text }
    var fence = ""
    return text.components(separatedBy: "\n").map { line in
        let t = line.drop { $0 == " " || $0 == "\t" }
        let mark = t.hasPrefix("```") ? "```" : t.hasPrefix("~~~") ? "~~~" : ""
        if !mark.isEmpty, fence.isEmpty || fence == mark { fence = fence.isEmpty ? mark : ""; return line }
        return fence.isEmpty ? named(line, links, images, words) : line
    }.joined(separator: "\n")
}
private func named(_ line: String, _ links: [DNamedLink], _ images: [String], _ words: DRefWords) -> String {
    let ns = line as NSString; var out = "", at = 0
    func put(_ uri: String, _ label: String) { let l = find(uri, links); out += "[" + esc(said(uri, label, l, words)) + "](" + target(uri, l) + ")" }
    for m in reMd.matches(in: line, range: NSRange(location: 0, length: ns.length)) {
        func g(_ n: Int) -> String? { m.range(at: n).location == NSNotFound ? nil : ns.substring(with: m.range(at: n)) }
        let whole = ns.substring(with: m.range)
        out += ns.substring(with: NSRange(location: at, length: m.range.location - at)); at = m.range.location + m.range.length
        if let code = g(2) { if let u = dRefURI(code) { put(u, "") } else { out += whole } }
        else if let dest = g(5) {
            let path = dFileURLPath(dest) ?? dest, label = g(4) ?? ""
            if g(3) == "!" {
                guard images.contains(path) else { out += whole; continue }
                let w = rePending.stringByReplacingMatches(in: label, range: NSRange(location: 0, length: (label as NSString).length), withTemplate: "")
                out += "[" + esc(w.isEmpty ? String(path.split { $0 == "/" || $0 == "\\" }.last ?? "") : w) + "](" + dest + ")"
            } else if dest.hasPrefix("backplane://"), let u = dRefURI(dest) { put(u, label) } else { out += whole }
        }
        else if g(6) != nil || g(7) != nil {
            let raw = trimmed(whole, ".,;:!?*_")
            if let u = dRefURI(raw) { put(u, ""); out += whole.dropFirst(raw.count) } else { out += whole }
        }
        else { out += whole }
    }
    return out + ns.substring(from: at)
}

/// Plain text (a person's own message) with its references by name, cut into runs: a name with its address, the rest read as `dLinkRuns` reads it.
struct DNamedText {
    var text = ""
    var runs: [(text: String, url: URL?)] = []
}
func dNameText(_ text: String, links: [DNamedLink], words: DRefWords) -> DNamedText {
    let ns = text as NSString; var out = DNamedText(), at = 0
    func plain(_ to: Int) { if to > at { let s = ns.substring(with: NSRange(location: at, length: to - at)); out.text += s; out.runs += dLinkRuns(s) } }
    for m in rePlain.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
        let raw = trimmed(ns.substring(with: m.range), ".,;:!?")
        guard let u = dRefURI(raw) else { continue }
        plain(m.range.location); at = m.range.location + (raw as NSString).length
        let l = find(u, links), w = said(u, "", l, words)
        out.text += w; out.runs.append((w, URL(string: target(u, l))))
    }
    plain(ns.length)
    return out
}

/// The wait before a picture that is still being made is asked for again: 1 s at first, never more than 30 s.
func dPictureAgain(_ tries: Int) -> Double { min(30, Double(1 << min(max(tries, 0), 5))) }
