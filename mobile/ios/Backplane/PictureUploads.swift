import Foundation

/// One picture of a draft on its way to the hub, or there.
@MainActor
final class PictureUpload {
    enum State { case up, there, refused, gone }
    let hub: String, thread: String, key: String, name: String, mime: String, bytes: Data
    fileprivate(set) var state = State.up
    /// A message has it: it stays, also when the draft no longer shows it.
    fileprivate(set) var taken = false
    fileprivate var waiters: [CheckedContinuation<Void, Never>] = []
    fileprivate var task: Task<Void, Never>?
    init(hub: String, thread: String, key: String, name: String, mime: String, bytes: Data) { self.hub = hub; self.thread = thread; self.key = key; self.name = name; self.mime = mime; self.bytes = bytes }
    /// When it is up, refused or taken out.
    func settled() async { while state == .up { await withCheckedContinuation { waiters.append($0) } } }
    fileprivate func settle(_ s: State) { state = s; let w = waiters; waiters = []; w.forEach { $0.resume() } }
}

/// Pictures of a draft go to the hub while the message is still being written (hub feature `attachPictures`, docs/PHONE-DATA.md), one after the other
/// and in pieces; web/src/picture-uploads.ts and Android's PictureUploads.kt are the same loop. The hub answers each piece with how much it holds, so
/// after a cut line, or the app put away, the upload goes on from there by itself.
@MainActor
final class PictureUploads {
    /// `have`: how much the hub holds, nil when it does not say (an older hub).
    struct Answer { var status: Int, have: Int? }
    struct Line {
        /// One piece; an empty one only asks. Throws when the line broke.
        var post: @MainActor (_ u: PictureUpload, _ at: Int, _ piece: Data, _ drop: Bool) async throws -> Answer
        /// After a failure: `seconds`, or less when the line is back.
        var pause: @MainActor (_ seconds: Double) async -> Void
        var now: @MainActor () -> Double
    }
    static let first = 256 << 10, least = 64 << 10, most = 2 << 20
    /// How long a piece should take: short enough to lose little to a cut, long enough that asking costs nothing.
    static let pieceSeconds = 4.0, longestPause = 15.0

    private let line: Line, hub: @MainActor () -> String, newKey: () -> String
    private var all: [PictureUpload] = [], queue: [PictureUpload] = [], busy = false
    init(line: Line, hub: @escaping @MainActor () -> String, newKey: @escaping () -> String = PictureUploads.key) { self.line = line; self.hub = hub; self.newKey = newKey }

    /// The pictures a thread's draft shows now: new ones go up, those taken out of it end.
    func draft(_ thread: String, _ pictures: [Data]) {
        let shown = find(thread, pictures)
        for u in all where u.hub == hub() && u.thread == thread && !u.taken && !shown.contains(where: { $0 === u }) { drop(u) }
    }
    /// The pictures of a message being sent, in its order; `release` when it is posted or given up.
    func take(_ thread: String, _ pictures: [Data]) -> [PictureUpload] { let us = find(thread, pictures); us.forEach { $0.taken = true }; return us }
    func release(_ us: [PictureUpload]) { all.removeAll { u in us.contains { $0 === u } } }
    /// Back in the draft: shown again, and dropped when it is taken out.
    func giveBack(_ us: [PictureUpload]) { us.forEach { $0.taken = false } }
    /// The hub no longer has it (a draft of days ago): from the start, under the same key.
    func again(_ u: PictureUpload) { if u.state == .there { u.state = .up; add(u) } }

    private func find(_ thread: String, _ pictures: [Data]) -> [PictureUpload] {
        var left = all.filter { $0.hub == hub() && $0.thread == thread && !$0.taken }
        return pictures.enumerated().map { i, b in
            if let k = left.firstIndex(where: { $0.bytes == b }) { return left.remove(at: k) }
            let (ext, mime) = Self.kind(b), u = PictureUpload(hub: hub(), thread: thread, key: newKey(), name: Self.name(i, ext), mime: mime, bytes: b)
            all.append(u); add(u); return u
        }
    }
    private func add(_ u: PictureUpload) {
        queue.append(u)
        if busy { return }
        busy = true
        Task {
            while !queue.isEmpty {
                let n = queue.removeFirst()
                if n.state == .up { let t = Task { await self.upload(n) }; n.task = t; await t.value }
            }
            busy = false
        }
    }
    private func drop(_ u: PictureUpload) {
        all.removeAll { $0 === u }; u.settle(.gone); u.task?.cancel()
        Task { _ = try? await line.post(u, 0, Data(), true) } // when it fails, the hub's own sweep takes it
    }
    private struct NotTaken: Error {}
    private func upload(_ u: PictureUpload) async {
        let size = u.bytes.count; var have = 0, piece = Self.first, pause = 1.0, asked = false
        while u.state == .up {
            do {
                // the first thing, and after each failure: how much is there
                let from = u.bytes.startIndex + have, body = asked ? u.bytes.subdata(in: from..<min(u.bytes.endIndex, from + piece)) : Data()
                let start = line.now(), r = try await line.post(u, have, body, false)
                guard u.state == .up else { return }
                // not now and not later (a hub or a thread without uploads, a proxy's limit), or an older hub in its place, which takes the piece for a whole file
                if (400...499).contains(r.status) && r.status != 408 && r.status != 429 || r.status == 200 && r.have == nil { u.settle(.refused); return }
                guard r.status == 200, let h = r.have, !asked || h > have else { throw NotTaken() }
                have = h
                if have >= size { u.settle(.there); return }
                if asked { pause = 1; piece = Int(min(Double(Self.most), max(Double(Self.least), Double(body.count) * Self.pieceSeconds / max(0.001, line.now() - start)))) }
                asked = true
            } catch {
                guard u.state == .up else { return }
                asked = false; piece = max(Self.least, piece / 2)
                await line.pause(pause); pause = min(Self.longestPause, pause * 2)
            }
        }
    }

    nonisolated static func key() -> String { (0..<8).map { _ in String(format: "%02x", UInt8.random(in: 0...255)) }.joined() }
    nonisolated static func kind(_ b: Data) -> (ext: String, mime: String) {
        let ext = b.starts(with: "GIF8".utf8) ? "gif" : b.starts(with: [0x89, 0x50, 0x4e, 0x47]) ? "png" : b.starts(with: "RIFF".utf8) && b.dropFirst(8).starts(with: "WEBP".utf8) ? "webp" : "jpg"
        return (ext, ext == "jpg" ? "image/jpeg" : "image/\(ext)")
    }
    nonisolated static func name(_ i: Int, _ ext: String) -> String { ext == "gif" ? "image-\(i + 1).gif" : "photo-\(i + 1).\(ext)" }
}
