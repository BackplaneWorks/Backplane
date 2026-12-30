import Foundation

/// The hub returns a SHA for the bytes submitted, even if the editor has moved on.
struct FileSubmission {
    let text: String
    func isCurrent(_ editor: String) -> Bool { editor == text }
}

// Files of the hub's machine on the phone (docs/file-links.md; the Android app's FileFetch.kt is the same rules): which tapped link is a file the hub
// serves, the address it is fetched from, and how a download that stopped goes on. Pure, Foundation only, so mobile/ios/Tests/FileFetchTests.swift runs it.

/// A file an assistant entry names that the hub serves (data/1 feature `fileLinks`): `open` is "view" (Backplane's viewers draw it) or "download".
struct DFileLink: Codable, Equatable {
    var path: String; var name: String; var size: Int64; var open: String; var project: String; var absPath: String
    enum CodingKeys: String, CodingKey { case path, name, size, open, project, absPath }
    init(path: String, name: String, size: Int64, open: String, project: String = "", absPath: String = "") {
        self.path = path; self.name = name; self.size = size; self.open = open; self.project = project; self.absPath = absPath
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        path = (try? c.decode(String.self, forKey: .path)) ?? ""; name = (try? c.decode(String.self, forKey: .name)) ?? ""
        size = (try? c.decode(Int64.self, forKey: .size)) ?? 0; open = (try? c.decode(String.self, forKey: .open)) ?? ""
        project = (try? c.decode(String.self, forKey: .project)) ?? ""; absPath = (try? c.decode(String.self, forKey: .absPath)) ?? ""
        if open.isEmpty { open = "download" }
    }
}

struct DownloadSource {
    let hub: String
    func accepts(_ key: String) -> Bool { !hub.isEmpty && key == hub }
    func key(_ route: String, _ query: [URLQueryItem]) -> String {
        var components = URLComponents()
        components.queryItems = query
        return "\(hub.utf8.count):" + hub + route + "?" + (components.percentEncodedQuery ?? "")
    }
}

enum FileFetch {
    static func refreshed(_ current: Data?, with reply: Data?) -> Data? { reply ?? current }

    // what the hub's share_route writes: the token, then the name with everything but [A-Za-z0-9._~-] percent-encoded (never `\`, `?`, `#`, `..`)
    private static let share = try! NSRegularExpression(pattern: "^/s/[0-9A-Fa-f]{48}/(?:[A-Za-z0-9._~-]|%[0-9A-Fa-f]{2})+$")
    private static let lineTail = try! NSRegularExpression(pattern: "(?::\\d{1,6}){1,2}$|#L\\d{1,6}(?:-L?\\d{1,6})?$")
    private static func whole(_ s: String) -> NSRange { NSRange(location: 0, length: (s as NSString).length) }

    /// A share's address (`/s/<token>/<name>`, written in a message): fetched as it is, the token its own credential.
    static func shareRoute(_ p: String) -> String? {
        var t = p.trimmingCharacters(in: .whitespaces)
        if let h = t.firstIndex(of: "#") { t = String(t[..<h]) }
        if let q = t.firstIndex(of: "?") { t = String(t[..<q]) }
        guard share.firstMatch(in: t, range: whole(t)) != nil, ![".", ".."].contains(t.split(separator: "/").last.map(String.init) ?? "") else { return nil }
        return t
    }
    /// A share's route carries its own credential: the device's token is not sent with it.
    static func isShare(_ route: String) -> Bool { route.hasPrefix("/s/") }
    /// The address of a route on the hub at `base`: a share's route as written (it is already percent-encoded), any other path encoded here.
    static func url(base: URL, route: String) -> URL? {
        guard var c = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return nil }
        // a Cloud Hub's base carries the path it is mounted at (Pairing.mount); every other base has none
        let mount = c.percentEncodedPath.hasSuffix("/") ? String(c.percentEncodedPath.dropLast()) : c.percentEncodedPath
        if isShare(route) { guard shareRoute(route) != nil else { return nil }; c.percentEncodedPath = mount + route } else { c.path = route; c.percentEncodedPath = mount + c.percentEncodedPath }
        return c.url
    }
    /// A path as a link carries it, without `file://`, `sandbox:`, fragment, query, or the line it points at (`a.rs:12`, `a.rs:3:4`, `a.rs#L4-L9`).
    static func bare(_ p: String) -> String {
        var s = p.trimmingCharacters(in: .whitespaces)
        if s.count >= 7, s.prefix(7).lowercased() == "file://" {
            var rest = String(s.dropFirst(7))
            if rest.hasPrefix("localhost/") { rest = String(rest.dropFirst("localhost".count)) }
            if let hash = rest.firstIndex(of: "#") { rest = String(rest[..<hash]) }
            if let q = rest.firstIndex(of: "?") { rest = String(rest[..<q]) }
            s = rest.removingPercentEncoding ?? rest
            if s.range(of: "^/[A-Za-z]:/", options: .regularExpression) != nil { s = String(s.dropFirst()) }
        } else if s.count >= 9, s.prefix(8).lowercased() == "sandbox:" {
            var rest = String(s.dropFirst(8))
            if rest.hasPrefix("//localhost/") { rest = String(rest.dropFirst("//localhost".count)) }
            else if rest.hasPrefix("///") { rest = String(rest.dropFirst(2)) }
            if let hash = rest.firstIndex(of: "#") { rest = String(rest[..<hash]) }
            if let q = rest.firstIndex(of: "?") { rest = String(rest[..<q]) }
            s = rest.removingPercentEncoding ?? rest
            if s.range(of: "^/[A-Za-z]:/", options: .regularExpression) != nil { s = String(s.dropFirst()) }
        }
        return lineTail.stringByReplacingMatches(in: s, range: whole(s), withTemplate: "")
    }
    /// The file of `files` a tapped path names, in the message's spelling (or resolved `absPath`).
    static func find(_ p: String, in files: [DFileLink]) -> DFileLink? {
        let b = bare(p)
        return files.first { $0.path == p || $0.path == b || bare($0.path) == b || (!$0.absPath.isEmpty && bare($0.absPath) == b) }
    }
    /// A thread of another machine (`<link>~<id>`) is named on the request; this hub's own thread is not.
    static func far(_ thread: String) -> Bool { thread.contains("~") }
    /// `/file`'s query.
    static func fileQuery(path: String, thread: String) -> [URLQueryItem] {
        [URLQueryItem(name: "path", value: path)] + (far(thread) ? [URLQueryItem(name: "thread", value: thread)] : [])
    }
    /// The name a share saves as: its last part, percent-decoding undone.
    static func shareName(_ route: String) -> String { let l = route.split(separator: "/").last.map(String.init) ?? route; return l.removingPercentEncoding ?? l }
    static func clipboardName(_ name: String, path: String) -> String {
        let candidate = name.isEmpty ? path : name
        return safeName((candidate.replacingOccurrences(of: "\\", with: "/") as NSString).lastPathComponent)
    }
    /// A name safe to be a file's: no folder in it.
    static func safeName(_ n: String) -> String {
        let t = n.replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "\\", with: "_").trimmingCharacters(in: .whitespaces)
        return t.isEmpty || t == "." || t == ".." ? "download" : t
    }

    /// The headers that ask for the rest of a file: none from nothing (or without the tag the first answer had: the start again), else the range and its tag.
    static func ask(have: Int64, etag: String) -> [String: String] { have <= 0 || etag.isEmpty ? [:] : ["Range": "bytes=\(have)-", "If-Range": etag] }

    enum Step: Equatable {
        /// Write from `from` (0: truncate the `.part` and start over; else append); `total` the whole file's length, -1 unknown.
        case write(from: Int64, total: Int64)
        /// Nothing more to fetch: the `.part` is the file.
        case done
        /// The `.part` is no good (a range that does not join it): drop it and ask for the whole file.
        case again
        /// The hub refused: show its own words when it sent some.
        case fail(String)
    }
    private static let contentRange = try! NSRegularExpression(pattern: "^bytes (\\d+)-(\\d+)/(\\d+|\\*)$")
    private static let unsatisfied = try! NSRegularExpression(pattern: "^bytes \\*/(\\d+)$")
    private static func group(_ r: NSRegularExpression, _ s: String, _ i: Int) -> String? {
        guard let m = r.firstMatch(in: s, range: whole(s)), let g = Range(m.range(at: i), in: s) else { return nil }
        return String(s[g])
    }
    /// The answer's status and headers made a Step. `have`: the bytes the `.part` holds and was asked to go on from.
    static func step(code: Int, have: Int64, contentRange cr: String?, contentLength: Int64, body: String = "") -> Step {
        let r = (cr ?? "").trimmingCharacters(in: .whitespaces)
        switch code {
        case 206:
            guard let a = group(contentRange, r, 1).flatMap({ Int64($0) }), a == have else { return .again }
            return .write(from: have, total: group(contentRange, r, 3).flatMap { Int64($0) } ?? -1)
        case 200: return .write(from: 0, total: contentLength)
        case 416:
            if let t = group(unsatisfied, r, 1).flatMap({ Int64($0) }), t == have { return .done }
            return .again
        default:
            let t = String(body.trimmingCharacters(in: .whitespacesAndNewlines).prefix(200))
            return .fail(t.isEmpty ? "HTTP \(code)" : t)
        }
    }
    /// Whether a `.part` of `have` bytes is the whole file.
    static func complete(have: Int64, total: Int64) -> Bool { total >= 0 && have == total }
    /// How long to wait before try `n` (1, 2, …) after a dropped connection, in seconds.
    static func backoff(_ n: Int) -> Double { min(30, Double(1 << min(max(n - 1, 0), 5))) }
    static let tries = 6
}

/// Pure policy & CSP isolation helpers for previewing self-contained HTML reports on iOS (#2433).
enum DHTMLReportPreview {
    static let maxBytes = 8 * 1024 * 1024
    static let cspMeta = #"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' blob: data:; style-src 'unsafe-inline' blob: data:; img-src data: blob:; font-src data: blob:; media-src data: blob:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';">"#
    private static let doctype = try! NSRegularExpression(pattern: "^\\s*<!doctype\\b[^>]*>", options: [.caseInsensitive])

    static func isHTMLPath(_ path: String) -> Bool {
        let e = (path as NSString).pathExtension.lowercased()
        return e == "html" || e == "htm"
    }

    // Editable HTML owns its preview so toggling modes keeps the source draft alive.
    static func separatePreview(path: String, data: Data, line: Int, requested: Bool) -> Bool {
        requested && line == 0 && data.count >= 200_000 && isPreviewable(path: path, data: data)
    }

    static func isPreviewable(path: String, data: Data) -> Bool {
        isHTMLPath(path) && !data.isEmpty && data.count <= maxBytes && !data.contains(0)
    }

    /// Puts a strict no-network Content-Security-Policy meta tag ahead of everything the file can run. A meta policy only binds
    /// what the parser reaches after it, so it goes first in the document (right after a leading doctype, which keeps standards
    /// mode), never after the file's own `<head>`: a script the file puts before its `<head>` would otherwise run unrestricted.
    static func isolatedHTML(from data: Data) -> String {
        var raw = String(decoding: data, as: UTF8.self)
        if raw.hasPrefix("\u{FEFF}") { raw.removeFirst() }
        if let m = doctype.firstMatch(in: raw, range: NSRange(location: 0, length: (raw as NSString).length)),
           let r = Range(m.range, in: raw) {
            return String(raw[..<r.upperBound]) + "\n" + cspMeta + "\n" + String(raw[r.upperBound...])
        }
        return cspMeta + "\n" + raw
    }

    /// Only the initial opaque `about:blank` document load is allowed; external URLs and local files are blocked.
    static func allowsNavigation(url: URL?) -> Bool {
        guard let url else { return true }
        return url.absoluteString.lowercased() == "about:blank"
    }
}

struct DFileLoaded: Decodable { let text: String; let sha: String; let binary: Bool?; let truncated: Bool?
    func hasEdits(_ buffer: String) -> Bool { editable && buffer != text }

    static func apply(_ reply: Self?, preview: String, loaded: inout Self?, text: inout String) -> Bool {
        guard let file = reply else { return false }
        guard loaded == nil || file.editable else { return true }
        loaded = file
        text = file.display(preview)
        return true
    }
    func display(_ preview: String) -> String { editable ? text : preview }
    var editable: Bool { !sha.isEmpty && binary != true && truncated != true }
}
