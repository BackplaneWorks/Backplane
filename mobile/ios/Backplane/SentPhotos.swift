import Foundation

/// Messages with pictures that were sent and are not posted yet, on disk: they outlive the app. One folder each, written whole under another name and
/// then renamed; gone when its row is: the hub has the message, the person takes it back or removes it, the hub is forgotten. Drafts are not kept. The folder is no part of the phone's backups.
/// Pure (test: Tests/SentPhotosTests.swift). Android: SentPhotos.kt.
struct SentPhotos {
    struct Picture: Codable, Equatable {
        /// Where it goes up at the hub; nil: the message carries it itself (an older hub).
        var key: String?
        var name: String, mime: String, bytes: Int
        var data = Data()
        enum CodingKeys: String, CodingKey { case key, name, mime, bytes }
        init(key: String?, name: String, mime: String, data: Data) { self.key = key; self.name = name; self.mime = mime; self.bytes = data.count; self.data = data }
    }
    struct File: Codable, Equatable { var name: String, path: String }
    /// `words`: what the bubble shows; `text`: what is sent (with a line for each file). `older`: the Unsent texts of its thread that go before it.
    /// `voice`: the mark of a dictated one, as JSON.
    struct Message: Codable, Equatable {
        var hub: String, thread: String, clientId: String, words: String, text: String, at: Int, pictures: [Picture]
        var replyTo: [String: String]? = nil, voice: String? = nil, files: [File] = [], older: [String] = []
        /// Given up, it waits for the person ("Not sent"); the others go on by themselves after a start. A file beside the message, not in it.
        var notSent = false
        enum CodingKeys: String, CodingKey { case hub, thread, clientId, words, text, at, pictures, replyTo, voice, files, older }
    }
    static let cap = 50 * 1024 * 1024
    private static let tmp = ".tmp", meta = "message.json", mark = "not-sent"
    let dir: URL
    var cap = Self.cap
    var now: () -> Date = { Date() }

    /// False: not kept (all of them together would be over the cap, or the disk said no); it is sent all the same.
    @discardableResult func keep(_ m: Message) -> Bool {
        let fm = FileManager.default, to = dir.appendingPathComponent(m.clientId), t = dir.appendingPathComponent(m.clientId + Self.tmp)
        if fm.fileExists(atPath: to.path) { return true }
        guard held() + m.pictures.reduce(0, { $0 + $1.bytes }) <= cap else { return false }
        do {
            try? fm.removeItem(at: t)
            try fm.createDirectory(at: t, withIntermediateDirectories: true)
            var d = dir, v = URLResourceValues(); v.isExcludedFromBackup = true; try? d.setResourceValues(v)
            for (i, p) in m.pictures.enumerated() { try p.data.write(to: t.appendingPathComponent("\(i)")) }
            try JSONEncoder().encode(m).write(to: t.appendingPathComponent(Self.meta))
            try fm.moveItem(at: t, to: to)
            return true
        } catch { try? fm.removeItem(at: t); return false }
    }
    /// It ended as "Not sent", or the person said Retry.
    func notSent(_ clientId: String, _ on: Bool) {
        let f = dir.appendingPathComponent(clientId).appendingPathComponent(Self.mark)
        if on { try? Data().write(to: f) } else { try? FileManager.default.removeItem(at: f) } // no folder: nothing is written
    }
    func drop(_ clientId: String) { try? FileManager.default.removeItem(at: dir.appendingPathComponent(clientId)) }
    func forget(_ hub: String) { for f in folders() where head(f)?.hub == hub { try? FileManager.default.removeItem(at: f) } }
    /// A hub's, in the order they were sent. Skip incomplete messages. A later read may get the whole message back.
    func of(_ hub: String) -> [Message] {
        folders().compactMap { f in
            guard let h = head(f) else { return nil }
            guard h.hub == hub else { return nil }
            return whole(f, h)
        }.sorted { $0.at < $1.at }
    }
    func one(_ clientId: String) -> Message? { let f = dir.appendingPathComponent(clientId); return head(f).flatMap { whole(f, $0) } }

    private func older(_ f: URL, days: Int) -> Bool {
        guard let date = try? f.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate else { return false }
        return now().timeIntervalSince(date) > Double(days) * 86_400
    }
    private func folders() -> [URL] {
        let fm = FileManager.default
        return ((try? fm.contentsOfDirectory(atPath: dir.path)) ?? []).compactMap { name in
            let f = dir.appendingPathComponent(name)
            if name.hasSuffix(Self.tmp), older(f, days: 1) { try? fm.removeItem(at: f); return nil }
            return f
        }
    }
    // Keep even a damaged message, but after two weeks only complete messages use the allowance.
    private func held() -> Int {
        folders().reduce(0) { n, f in
            guard let h = head(f) else { return n }
            if older(f, days: 14), whole(f, h) == nil { return n }
            return n + h.pictures.reduce(0) { $0 + $1.bytes }
        }
    }
    private func head(_ f: URL) -> Message? {
        f.lastPathComponent.hasSuffix(Self.tmp) ? nil : (try? Data(contentsOf: f.appendingPathComponent(Self.meta))).flatMap { try? JSONDecoder().decode(Message.self, from: $0) }
    }
    private func whole(_ f: URL, _ h: Message) -> Message? {
        var m = h; m.notSent = FileManager.default.fileExists(atPath: f.appendingPathComponent(Self.mark).path)
        for i in m.pictures.indices {
            guard let d = try? Data(contentsOf: f.appendingPathComponent("\(i)")), d.count == m.pictures[i].bytes else { return nil }
            m.pictures[i].data = d
        }
        return m
    }
}
