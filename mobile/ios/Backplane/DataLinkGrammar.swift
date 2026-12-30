import Foundation

// What in a message's text is a link, as the phone finds it (the Android app's DataLinkGrammar.kt is the same rules): web addresses, backplane:// links, emails,
// phone numbers and file paths (src/x.rs:12). Pure, Foundation only, so mobile/ios/Tests/LinkGrammarTests.swift runs it without the app.
// The hub decides what a backplane:// link or a path opens (link.resolve); this only says where the link is and what to hand it.

/// A path written in text, as a URL the text can carry: bppath:<percent-encoded path[:line]>
struct LinkOrigin {
    let hub: String
    func accepts(_ current: String) -> Bool { hub == current }
}

let dPathScheme = "bppath"
func dPathURL(_ p: String) -> URL? { URL(string: dPathScheme + ":" + (p.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed.subtracting(CharacterSet(charactersIn: ":"))) ?? p)) }
func dPathFrom(_ u: URL) -> String? {
    if u.scheme == dPathScheme { return String(u.absoluteString.dropFirst(dPathScheme.count + 1)).removingPercentEncoding }
    if u.scheme?.lowercased() == "file" { return dFileURLPath(u.absoluteString) }
    if u.scheme?.lowercased() == "sandbox" { return dSandboxURLPath(u.absoluteString) }
    return nil
}

/// Decodes a `sandbox:/...` (or `sandbox:///...`) URL emitted by sandboxed agents into a hub filesystem path.
func dSandboxURLPath(_ s: String) -> String? {
    let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
    guard t.count >= 9, t.prefix(8).lowercased() == "sandbox:" else { return nil }
    var rest = String(t.dropFirst(8))
    if rest.hasPrefix("//localhost/") { rest = String(rest.dropFirst("//localhost".count)) }
    else if rest.hasPrefix("///") { rest = String(rest.dropFirst(2)) }
    var anchor = ""
    if let hash = rest.firstIndex(of: "#") {
        let frag = String(rest[rest.index(after: hash)...])
        rest = String(rest[..<hash])
        if let r = frag.range(of: "^L\\d{1,6}(?:-L?\\d{1,6})?$", options: .regularExpression) {
            anchor = "#" + String(frag[r])
        }
    }
    if let q = rest.firstIndex(of: "?") { rest = String(rest[..<q]) }
    var decoded = rest.removingPercentEncoding ?? rest
    if decoded.range(of: "^/[A-Za-z]:/", options: .regularExpression) != nil { decoded = String(decoded.dropFirst()) }
    let isWinAbs = decoded.range(of: "^[A-Za-z]:/", options: .regularExpression) != nil
    guard !decoded.isEmpty, !decoded.contains("\0"), decoded.hasPrefix("/") || decoded.hasPrefix("~/") || isWinAbs else { return nil }
    return decoded + anchor
}

/// Decodes a `file://` URL into a hub filesystem path (preserving `#L<line>` anchors, stripping other fragments/queries and `localhost`).
func dFileURLPath(_ s: String) -> String? {
    let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
    guard t.count >= 7, t.prefix(7).lowercased() == "file://" else { return nil }
    var rest = String(t.dropFirst(7))
    if rest.hasPrefix("localhost/") { rest = String(rest.dropFirst("localhost".count)) }
    var anchor = ""
    if let hash = rest.firstIndex(of: "#") {
        let frag = String(rest[rest.index(after: hash)...])
        rest = String(rest[..<hash])
        if let r = frag.range(of: "^L\\d{1,6}(?:-L?\\d{1,6})?$", options: .regularExpression) {
            anchor = "#" + String(frag[r])
        }
    }
    if let q = rest.firstIndex(of: "?") { rest = String(rest[..<q]) }
    var decoded = rest.removingPercentEncoding ?? rest
    if decoded.range(of: "^/[A-Za-z]:/", options: .regularExpression) != nil { decoded = String(decoded.dropFirst()) }
    let isWinAbs = decoded.range(of: "^[A-Za-z]:/", options: .regularExpression) != nil
    guard !decoded.isEmpty, decoded.hasPrefix("/") || decoded.hasPrefix("~/") || isWinAbs else { return nil }
    return decoded + anchor
}

/// A `/s/<48-hex>/<name>` share route (mirrors `native/host/src/md/links.rs::share_route`), with query/fragment stripped.
func dShareRoute(_ raw: String) -> String? {
    let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    guard full(t, reShare) else { return nil }
    var clean = t
    if let h = clean.firstIndex(of: "#") { clean = String(clean[..<h]) }
    if let q = clean.firstIndex(of: "?") { clean = String(clean[..<q]) }
    guard ![".", ".."].contains(clean.split(separator: "/").last.map(String.init) ?? "") else { return nil }
    return clean
}

/// A `/blob/<id>` content-addressed image route (mirrors `native/host/src/md/links.rs::blob_route`).
func dBlobRoute(_ raw: String) -> String? {
    var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if let h = s.firstIndex(of: "#") { s = String(s[..<h]) }
    if let q = s.firstIndex(of: "?") { s = String(s[..<q]) }
    guard s.hasPrefix("/blob/") else { return nil }
    let id = String(s.dropFirst("/blob/".count))
    guard !id.isEmpty, id != ".", id != "..", !id.contains("..") else { return nil }
    guard id.utf8.allSatisfy({ b in
        (b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122) || b == 46 || b == 95 || b == 45
    }) else { return nil }
    return "/blob/" + id
}

/// A hub-served inline image route allowed in chat markdown (`![alt](/s/...)` or `![alt](/blob/...)`).
func dInlineImageRoute(_ raw: String) -> String? {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    var dest: String
    if trimmed.hasPrefix("<"), let gt = trimmed.dropFirst().firstIndex(of: ">") {
        dest = String(trimmed[trimmed.index(after: trimmed.startIndex)..<gt])
    } else {
        dest = trimmed
        if let sp = dest.firstIndex(of: " ") { dest = String(dest[..<sp]) }
        dest = dest.trimmingCharacters(in: CharacterSet(charactersIn: "<>"))
    }
    return dShareRoute(dest) ?? dBlobRoute(dest)
}

/// Whether `raw` is an absolute or self-rooted path (mirrors `web/src/md.ts::isAbsoluteOrSelfRootedPath`).
func dIsAbsoluteOrSelfRootedPath(_ raw: String) -> Bool {
    let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if t.isEmpty { return false }
    if dShareRoute(t) != nil || dFileURLPath(t) != nil || dSandboxURLPath(t) != nil { return true }
    if t.hasPrefix("backplane://") { return true }
    if (t.hasPrefix("/") && !t.hasPrefix("//")) || t.hasPrefix("~/") { return true }
    if t.range(of: "^[A-Za-z]:[/\\\\]", options: .regularExpression) != nil || t.hasPrefix("\\\\") { return true }
    return false
}

/// Splits a paragraph into text segments and inline hub-served images (`![alt](/s/...)` or `![alt](/blob/...)`),
/// skipping inline code spans so `` `![x](/blob/a)` `` stays literal text.
func dSplitInlineHubImages(_ text: String) -> [(isImage: Bool, alt: String, value: String)] {
    let s = Array(text)
    var out: [(Bool, String, String)] = []
    var plain = ""
    func flush() {
        let t = plain.trimmingCharacters(in: .whitespacesAndNewlines)
        if !t.isEmpty { out.append((false, "", t)) }
        plain = ""
    }
    var i = 0
    while i < s.count {
        let c = s[i]
        if c == "\\" && i + 1 < s.count {
            plain.append(c); plain.append(s[i + 1]); i += 2; continue
        }
        if c == "`" {
            var n = 0; while i + n < s.count && s[i + n] == "`" { n += 1 }
            let tick = [Character](repeating: "`", count: n)
            var e = i + n
            var found = -1
            while e + n <= s.count {
                if Array(s[e..<(e + n)]) == tick { found = e; break }
                e += 1
            }
            if found >= 0 {
                plain += String(s[i..<(found + n)])
                i = found + n; continue
            }
            plain += String(tick); i += n; continue
        }
        if c == "!" && i + 1 < s.count && s[i + 1] == "[" {
            var d = 0, j = i + 1, close = -1
            while j < s.count {
                if s[j] == "\\" { j += 2; continue }
                if s[j] == "[" { d += 1 } else if s[j] == "]" { d -= 1; if d == 0 { close = j; break } }
                j += 1
            }
            if close > 0 && close + 1 < s.count && s[close + 1] == "(" {
                var pd = 0, k = close + 1, end = -1
                while k < s.count {
                    if s[k] == "(" { pd += 1 } else if s[k] == ")" { pd -= 1; if pd == 0 { end = k; break } }
                    k += 1
                }
                if end > 0 {
                    let rawDest = String(s[(close + 2)..<end])
                    if let route = dInlineImageRoute(rawDest) {
                        let alt = String(s[(i + 2)..<close])
                        flush()
                        out.append((true, alt, route))
                        i = end + 1; continue
                    }
                }
            }
        }
        plain.append(c); i += 1
    }
    flush()
    return out
}

/// Converts a markdown link destination into a URL (`bppath:` for `file://` and hub paths, otherwise a web/app URL).
/// When `allowRelativePaths` is false (bots / unbound chats), bare relative paths return `nil` so they stay plain text.
func dLinkURL(_ raw: String, allowRelativePaths: Bool = true) -> URL? {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    var url: String
    if trimmed.hasPrefix("<"), let gt = trimmed.dropFirst().firstIndex(of: ">") {
        url = String(trimmed[trimmed.index(after: trimmed.startIndex)..<gt])
    } else {
        url = trimmed
        if let sp = url.firstIndex(of: " ") { url = String(url[..<sp]) }
        url = url.trimmingCharacters(in: CharacterSet(charactersIn: "<>"))
    }
    if let p = dFileURLPath(url) ?? dSandboxURLPath(url) { return dPathURL(p) }
    if let clean = dShareRoute(url) { return dPathURL(clean) }
    if dIsPathText(url) {
        if !allowRelativePaths && !dIsAbsoluteOrSelfRootedPath(url) { return nil }
        return dPathURL(url)
    }
    let isWinDrivePath = url.range(of: "^[A-Za-z]:[/\\\\]", options: .regularExpression) != nil || url.hasPrefix("\\\\")
    let lower = url.lowercased()
    if url.hasPrefix("#") || lower.hasPrefix("javascript:") || lower.hasPrefix("data:") || lower.hasPrefix("vbscript:") { return nil }
    let hasSchemePrefix = url.range(of: "^[A-Za-z][A-Za-z0-9+.-]*:", options: .regularExpression) != nil
    let looksLikeLineColon = url.range(of: "^[^:/\\\\]+(?::\\d{1,6}){1,2}(?:#.*)?$", options: .regularExpression) != nil
    let hasNonPathScheme = !isWinDrivePath && hasSchemePrefix && (lower.hasPrefix("tel:") || !looksLikeLineColon)
    if !url.isEmpty && !url.hasPrefix("//") && !hasNonPathScheme {
        if !allowRelativePaths && !dIsAbsoluteOrSelfRootedPath(url) { return nil }
        var rest = url
        var anchor = ""
        if let hash = rest.firstIndex(of: "#") {
            let frag = String(rest[rest.index(after: hash)...])
            rest = String(rest[..<hash])
            if let r = frag.range(of: "^L\\d{1,6}(?:-L?\\d{1,6})?$", options: .regularExpression) {
                anchor = "#" + String(frag[r])
            }
        }
        if let q = rest.firstIndex(of: "?") { rest = String(rest[..<q]) }
        let decoded = rest.removingPercentEncoding ?? rest
        if !decoded.isEmpty && !decoded.contains("\0") { return dPathURL(decoded + anchor) }
    }
    return URL(string: url) ?? URL(string: url.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? "")
}

private func rx(_ p: String) -> NSRegularExpression { try! NSRegularExpression(pattern: p) }
private let reEmail = rx("^[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(\\.[A-Za-z0-9-]+)*\\.[A-Za-z]{2,}$")
// a path has a slash and a last part with an extension, or is a file with a known extension; an optional :line or :line:col
private let rePath = rx("^(?:~/|/|\\./|\\.\\./)?(?:[A-Za-z0-9_.@+-]+/)+[A-Za-z0-9_@+-][A-Za-z0-9_.@+-]*\\.[A-Za-z0-9]{1,10}(?::\\d{1,6}){0,2}(?:#L\\d{1,6}(?:-L?\\d{1,6})?)?$")
private let reFile = rx("^[A-Za-z0-9_@+-][A-Za-z0-9_.@+-]*\\.(?:rs|swift|kt|kts|java|js|jsx|ts|tsx|py|go|c|h|cc|cpp|hpp|m|mm|md|markdown|txt|toml|json|yaml|yml|lock|sh|css|html|htm|sql|kicad_pcb|kicad_sch|kicad_pro|kicad_sym|kicad_mod|kicad_dru|PcbDoc|SchDoc|PrjPcb|pcbdoc|schdoc|prjpcb|PCBDOC|SCHDOC|PRJPCB|step|stp|sc|solidcraft|iges|igs|stl|3mf|obj|glb|gbr|gbrjob|gtl|gbl|gts|gbs|gto|gbo|gtp|gbp|gko|gm1|gml|drl|xln|dxf|zip|pdf|csv|log|ini|cfg|gradle|xml|svg|png|jpg|jpeg|webp|gif)(?::\\d{1,6}){0,2}(?:#L\\d{1,6}(?:-L?\\d{1,6})?)?$")
private let rePhone = rx("^(?:\\+\\d{1,3}[ .-]?)?(?:\\(\\d{3}\\)[ .-]?|\\d{3}[ .-])\\d{3}[ .-]\\d{4}(?!\\d)|^\\+\\d{1,3}(?:[ .-]?\\d{2,4}){2,4}(?!\\d)")

private func full(_ s: String, _ r: NSRegularExpression) -> Bool { r.firstMatch(in: s, range: NSRange(location: 0, length: (s as NSString).length)) != nil }
private func lead(_ s: String, _ r: NSRegularExpression) -> Int? {
    guard let m = r.firstMatch(in: s, range: NSRange(location: 0, length: (s as NSString).length)) else { return nil }
    return (s as NSString).substring(to: m.range.length).count
}

// a share's address (docs/file-links.md, `/s/<token>/<name>`): its name may have no extension, or be percent-encoded
private let reShare = rx("^/s/[0-9A-Fa-f]{48}/(?:[A-Za-z0-9._~-]|%[0-9A-Fa-f]{2})+(?:[?#][^\\s]*)?$")
func dIsPathText(_ t: String) -> Bool { !t.hasPrefix("http") && !t.contains("://") && (full(t, rePath) || full(t, reFile) || full(t, reShare)) }

/// Whether a link may start before s[i]: after a space, a new line or an opening mark, never inside a word.
private func boundary(_ s: [Character], _ i: Int) -> Bool {
    if i == 0 { return true }
    let p = s[i - 1]
    return p.isWhitespace || "([{<\"'`,;:".contains(p)
}

/// The email, phone number or path that starts at s[i], as (end, url). Web addresses are the caller's (they know their schemes).
func dAutoLink(_ s: [Character], _ i: Int, allowRelativePaths: Bool = true) -> (end: Int, url: URL)? {
    guard i < s.count, boundary(s, i) else { return nil }
    let c = s[i]
    guard c.isLetter || c.isNumber || "+(/.~_@".contains(c) else { return nil }
    var e = i; while e < s.count, !s[e].isWhitespace, e - i < 300 { e += 1 }
    var tok = Array(s[i..<e])
    while let l = tok.last, ".,;:!?)]}>'\"*`".contains(l) {
        if l == ")" && tok.filter({ $0 == "(" }).count >= tok.filter({ $0 == ")" }).count { break }
        tok.removeLast()
    }
    if !tok.isEmpty {
        let t = String(tok)
        if full(t, reEmail), let u = URL(string: "mailto:" + t) { return (i + tok.count, u) }
        if dIsPathText(t), (allowRelativePaths || dIsAbsoluteOrSelfRootedPath(t)), let u = dPathURL(t) { return (i + tok.count, u) }
    }
    if c == "+" || c == "(" || c.isNumber {
        let rest = String(s[i..<min(s.count, i + 24)])
        if let n = lead(rest, rePhone) {
            let t = String(s[i..<(i + n)]); let digits = t.filter(\.isNumber)
            if digits.count >= 7, digits.count <= 15, let u = URL(string: "tel:" + (c == "+" ? "+" : "") + digits) { return (i + n, u) }
        }
    }
    return nil
}

/// Plain text cut into runs: (text, link?) — for a message that is not Markdown (a user's, a room post).
func dLinkRuns(_ text: String, allowRelativePaths: Bool = true) -> [(text: String, url: URL?)] {
    let s = Array(text); var out: [(String, URL?)] = []; var plain = ""; var i = 0
    func flush() { if !plain.isEmpty { out.append((plain, nil)); plain = "" } }
    while i < s.count {
        if let (e, u) = dWebLink(s, i) ?? dAutoLink(s, i, allowRelativePaths: allowRelativePaths) { flush(); out.append((String(s[i..<e]), u)); i = e; continue }
        plain.append(s[i]); i += 1
    }
    flush(); return out
}

/// An http(s)://, backplane:// or file:// address that starts at s[i], to the end of its characters (trailing marks and an unmatched ) stay out).
func dWebLink(_ s: [Character], _ i: Int) -> (end: Int, url: URL)? {
    if i > 0, s[i - 1].isLetter || s[i - 1].isNumber { return nil }
    let prefix = i + 8 <= s.count ? String(s[i..<i + 8]).lowercased() : String(s[i...]).lowercased()
    let isFile = prefix.hasPrefix("file://")
    let isSandbox = i + 9 <= s.count && String(s[i..<i + 9]).lowercased() == "sandbox:/"
    let isWeb = prefix.hasPrefix("http://") || prefix.hasPrefix("https://")
    let isBp = i + 12 <= s.count && String(s[i..<i + 12]) == "backplane://"
    guard isFile || isSandbox || isWeb || isBp else { return nil }
    var e = i; while e < s.count, !s[e].isWhitespace, !"<>\"'".contains(s[e]) { e += 1 }
    while e > i, ".,;:!?)]}*_".contains(s[e - 1]) {
        if s[e - 1] == ")" { let seg = s[i..<e]; if seg.filter({ $0 == "(" }).count >= seg.filter({ $0 == ")" }).count { break } }
        e -= 1
    }
    let raw = String(s[i..<e])
    if isFile || isSandbox {
        guard let p = isFile ? dFileURLPath(raw) : dSandboxURLPath(raw), let u = dPathURL(p) else { return nil }
        return (e, u)
    }
    guard let u = URL(string: raw) else { return nil }
    return (e, u)
}

/// Where a mailroom push card's button goes: true for an address outside Backplane (a pull request, a release: the system opens it), false for what
/// the hub resolves (`backplane://thread/…`, `backplane://room/…`, a path, `file://…`: its link.resolve). The hub knows only its own addresses, so a
/// pull request sent there answered "That link does not open here." The Android app's DataLinkGrammar.kt `pushLinkIsWeb` is the same rule.
func dPushLinkIsWeb(_ url: String) -> Bool {
    let u = url.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    return u.hasPrefix("https://") || u.hasPrefix("http://") || u.hasPrefix("mailto:")
}

/// Formats a user-visible failure note when opening a tapped link fails, naming the file or target alongside the reason (#2423).
func dLinkFailureNote(target: String?, reason: String) -> String {
    let why = reason.trimmingCharacters(in: .whitespacesAndNewlines)
    let fallback = why.isEmpty ? "That link does not open here." : why
    guard let raw = target?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return fallback }
    var clean = raw
    if let h = clean.firstIndex(of: "#") { clean = String(clean[..<h]) }
    if let q = clean.firstIndex(of: "?") { clean = String(clean[..<q]) }
    // Strip trailing :line or :line:col suffix from file paths.
    if let r = clean.range(of: #"(?::\d+){1,2}$"#, options: .regularExpression) { clean = String(clean[..<r.lowerBound]) }
    while clean.hasSuffix("/") || clean.hasSuffix("\\") { clean.removeLast() }
    let label = clean.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
    guard !label.isEmpty, label != "backplane:", !fallback.localizedCaseInsensitiveContains(label) else { return fallback }
    return "\(label): \(fallback)"
}
