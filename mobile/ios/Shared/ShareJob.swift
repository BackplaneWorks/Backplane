import Foundation

// Share to Backplane: where a shared thing can go, and the one send that takes it there. No view is in here, so the whole of it is tested outside an app
// (Tests/SurfaceTests.swift): a retry is the same message, a file is not uploaded twice, and a thread is not made twice.

struct ShareItem: Identifiable, Equatable {
    enum Kind: String { case file, image, link, text }
    var id = UUID().uuidString
    var kind: Kind
    var name = ""
    /// A copy on this phone's disk: a file is never held in memory.
    var file: URL?
    var text = ""
    var bytes: Int64 = 0
}
struct ShareModelOption: Identifiable {
    let provider: String
    let value: String
    let label: String
    var id: String { provider + "|" + value }

    static func selection(_ id: String, busy: Bool, current: [String: String]) -> [String: String] {
        guard !busy else { return current }
        let pair = id.split(separator: "|", maxSplits: 1).map(String.init)
        return pair.count == 2 ? ["provider": pair[0], "model": pair[1]] : [:]
    }
}

struct ShareTarget: Identifiable, Hashable {
    enum Kind: String { case bub, thread, project }
    var kind: Kind
    var hub: String
    var hubName: String
    /// The thread, or the project a new thread is made in.
    var ref: String
    var title: String
    var detail = ""
    var id: String { hub + "|" + kind.rawValue + "|" + ref }

    // models.list belongs to a hub. Switching projects on it starts no new request.
    func acceptsModels(from hub: String) -> Bool { kind == .project && self.hub == hub }

    struct Group: Identifiable { var title: String; var rows: [ShareTarget]; var id: String { title } }
    /// Bub of every hub, then threads that run or ran last, then projects. Only of hubs that answer: nothing can be sent to one that does not.
    static func groups(_ o: Overview) -> [Group] {
        let live = o.hubs.filter(\.live)
        let bubs = live.compactMap { h in h.glance.bub.flatMap { b in b.thread.isEmpty ? nil : ShareTarget(kind: .bub, hub: h.key, hubName: h.name, ref: b.thread, title: b.name.isEmpty ? "Bub" : b.name) } }
        var seen = Set(bubs.map { $0.hub + "|" + $0.ref })
        let threads = live.flatMap { h in (h.glance.threads + h.glance.recent).map { r in (h, r) } }.filter { !$0.1.thread.isEmpty && seen.insert($0.0.key + "|" + $0.1.thread).inserted }
            .sorted { ($0.1.at, $0.1.thread) > ($1.1.at, $1.1.thread) }.prefix(12)
            .map { h, r in ShareTarget(kind: .thread, hub: h.key, hubName: h.name, ref: r.thread, title: h.glance.streamer ? hidden("surface.hidden.thread", r.thread) : r.title, detail: h.glance.streamer ? "" : r.owner) }
        let projects = live.flatMap { h in h.glance.projects.map { p in ShareTarget(kind: .project, hub: h.key, hubName: h.name, ref: p.id, title: h.glance.streamer ? hidden("surface.share.hidden.project", p.id) : p.title) } }
        return [Group(title: Tr.k("surface.share.bub"), rows: bubs), Group(title: Tr.k("surface.share.threads"), rows: Array(threads)), Group(title: Tr.k("surface.share.projects"), rows: projects)].filter { !$0.rows.isEmpty }
    }
    /// "Private thread KT": no name, but the same two letters every time, so two of them are told apart.
    private static func hidden(_ key: String, _ id: String) -> String {
        let letters = Array("BCDFGHJKLMNPQRSTVWXZ")
        let n = id.utf8.reduce(UInt32(2166136261)) { ($0 ^ UInt32($1)) &* 16777619 }
        return Tr.k(key) + " " + String([letters[Int(n % 20)], letters[Int(n / 20 % 20)]])
    }
}

/// One send, kept as long as the sheet is open. Whatever part of it the hub already has is not done again.
@MainActor
final class ShareJob {
    /// How many of what another app gave could not be read.
    nonisolated static func lost(_ read: [ShareItem?]) -> Int { read.count { $0 == nil } }
    struct Wire {
        var call: (_ hub: String, _ method: String, _ params: [String: Any]) async throws -> Data
        /// Sends one file to the thread's folder on the hub and gives its path there; `sent` counts bytes.
        var upload: (_ hub: String, _ thread: String, _ item: ShareItem, _ sent: @escaping @Sendable (Int64) -> Void) async throws -> String
    }
    private struct Made: Decodable { struct T: Decodable { var id: String }; var thread: T }
    private(set) var clientId = UUID().uuidString
    private var threads: [String: String] = [:]
    private var starts: [String: String] = [:] // the id each new thread was asked for with: a try whose answer was lost is the same thread
    private var paths: [String: String] = [:]
    private var last = ""
    /// The hub did not say whether it has the last message: changing words or the destination (including a new thread’s model) can send a second message.
    private var unsure: (target: String, words: String, model: [String: String])?
    /// Whether pressing Send now would send something else than what may already have arrived.
    func differs(_ to: ShareTarget, words: String, model: [String: String] = [:]) -> Bool {
        guard let unsure else { return false }
        return unsure.target != to.id || unsure.words != words || (to.kind == .project && unsure.model != model)
    }
    let wire: Wire
    init(_ w: Wire) { wire = w }

    static func body(_ words: String, _ items: [ShareItem], paths: [String]) -> String {
        let said = [words.trimmingCharacters(in: .whitespacesAndNewlines)] + items.filter { $0.kind == .link || $0.kind == .text }.map(\.text)
        // the hub lists these lines back as the message's files, as it does the composer's own
        return (said.filter { !$0.isEmpty } + [paths.map { "[attachment: \($0)]" }.joined(separator: "\n")].filter { !$0.isEmpty }).joined(separator: "\n\n")
    }
    /// The first file the hub would refuse, so it is said before a byte is sent.
    static func tooBig(_ items: [ShareItem], maxMb: Int) -> ShareItem? { maxMb > 0 ? items.first { $0.bytes > Int64(maxMb) << 20 } : nil }

    /// Returns the thread it went to, once the hub has said it has the message.
    func send(_ to: ShareTarget, words: String, items: [ShareItem], model: [String: String] = [:], progress: @escaping @Sendable (Double) -> Void = { _ in }) async throws -> String {
        var thread = to.ref
        if to.kind == .project {
            let k = to.id + "|" + model.sorted { $0.key < $1.key }.map { $0.key + "=" + $0.value }.joined(separator: "&")
            if let t = threads[k] { thread = t } else {
                let id = starts[k] ?? UUID().uuidString; starts[k] = id
                let d = try await wire.call(to.hub, "thread.create", model.merging(["project": to.ref, "permission": "ask", "clientId": id]) { _, b in b })
                thread = try JSONDecoder().decode(Made.self, from: d).thread.id
                threads[k] = thread
            }
        }
        let files = items.filter { $0.kind == .file || $0.kind == .image }, all = max(1, files.reduce(0) { $0 + $1.bytes })
        var done: Int64 = 0, sent: [String] = []
        for f in files {
            let k = to.hub + "|" + thread + "|" + f.id
            let path: String
            if let p = paths[k] { path = p } else {
                let before = done
                path = try await wire.upload(to.hub, thread, f) { n in progress(min(1, Double(before + n) / Double(all))) }
                paths[k] = path
            }
            sent.append(path); done += f.bytes; progress(min(1, Double(done) / Double(all)))
        }
        let text = Self.body(words, items, paths: sent)
        // the same words to the same thread are the same message, however often Send is pressed; other words are another
        let this = to.hub + "|" + thread + "|" + text
        if !last.isEmpty, last != this { clientId = UUID().uuidString }
        last = this
        unsure = (to.id, words, model)
        do { _ = try await wire.call(to.hub, "message.send", ["thread": thread, "text": text, "clientId": clientId]) }
        catch let e as HubWire.Refused { unsure = nil; throw e } // it said no: nothing arrived
        unsure = nil
        return thread
    }
}

/// `POST /attach` on a hub from the vault (native/host/src/files/attach_http.rs), streamed from disk.
enum HubFiles {
    static func url(_ socket: URL, thread: String, key: String, name: String) -> URL? {
        guard var c = URLComponents(url: socket, resolvingAgainstBaseURL: false) else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.path = (c.path.hasSuffix("/ws") ? String(c.path.dropLast(3)) : "") + "/attach"
        c.queryItems = (c.queryItems ?? []).filter { $0.name == "token" } + [URLQueryItem(name: "thread", value: thread), URLQueryItem(name: "key", value: key), URLQueryItem(name: "name", value: name)]
        return c.url
    }
    private final class Counter: NSObject, URLSessionTaskDelegate {
        let sent: @Sendable (Int64) -> Void
        init(_ s: @escaping @Sendable (Int64) -> Void) { sent = s }
        func urlSession(_ s: URLSession, task: URLSessionTask, didSendBodyData n: Int64, totalBytesSent: Int64, totalBytesExpectedToSend: Int64) { sent(totalBytesSent) }
    }
    static func upload(_ socket: URL, thread: String, _ item: ShareItem, sent: @escaping @Sendable (Int64) -> Void) async throws -> String {
        // the key is the item's own, so a file sent again after a break replaces its first half
        guard let file = item.file, let u = url(socket, thread: thread, key: String(item.id.replacingOccurrences(of: "-", with: "").prefix(8)).lowercased(), name: item.name.isEmpty ? "file" : item.name) else { throw HubWire.Refused(message: Tr.k("upload.failed")) }
        var r = URLRequest(url: u, timeoutInterval: 60); r.httpMethod = "POST"; r.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        return try path(try await URLSession.shared.upload(for: r, fromFile: file, delegate: Counter(sent)).0)
    }
    static func path(_ answer: Data) throws -> String {
        let j = (try? JSONSerialization.jsonObject(with: answer)) as? [String: Any] ?? [:]
        if let p = j["attached"] as? String, !p.isEmpty { return p }
        if j["uiError"] as? String == "upload.cap" { throw HubWire.Refused(message: Tr.upload_cap(mb: j["uiDetail"] as? String ?? "")) }
        throw HubWire.Refused(message: (j["text"] as? String).map { Tr.t($0) } ?? Tr.k("upload.failed"))
    }
}
