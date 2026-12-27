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
    /// What is up or on its way, with its bytes, until its message is posted or it leaves the draft.
    private var all: [PictureUpload] = [], busy = false
    private var piece = PictureUploads.first, pause = 1.0
    init(line: Line, hub: @escaping @MainActor () -> String, newKey: @escaping () -> String = PictureUploads.key) { self.line = line; self.hub = hub; self.newKey = newKey }

    /// The hub is there (again), or there is something new to do. Only pictures of the hub in use go; those of another rest until it is in use again.
    func wake() {
        if busy || next() == nil { return }
        busy = true
        Task { while let u = next() { let t = Task { await self.upload(u) }; u.task = t; await t.value }; busy = false }
    }
    /// A message that is sent goes before a draft.
    private func next() -> PictureUpload? { let h = hub(), us = all.filter { $0.state == .up && $0.hub == h }; return us.first { $0.taken } ?? us.first }
    /// The hub is forgotten: its uploads end, and a message that waits for them too.
    func forget(_ hub: String) { for u in all where u.hub == hub { all.removeAll { $0 === u }; u.settle(.gone); u.task?.cancel() } }

    /// The pictures a thread's draft shows now: new ones go up, those taken out of it end.
    func draft(_ thread: String, _ pictures: [Data]) {
        let shown = find(thread, pictures)
        for u in all where u.hub == hub() && u.thread == thread && !u.taken && !shown.contains(where: { $0 === u }) { drop(u) }
        wake()
    }
    /// The pictures of a message being sent, in its order; `release` when it is posted or given up.
    func take(_ thread: String, _ pictures: [Data]) -> [PictureUpload] { let us = find(thread, pictures); us.forEach { $0.taken = true }; wake(); return us }
    /// Pictures of a message kept on disk (SentPhotos), after the app was closed: taken to be up under their old keys. If one is not, the hub says so, and
    /// `again` goes on from what is there.
    func restore(hub: String, thread: String, _ pictures: [(key: String, name: String, mime: String, bytes: Data)]) -> [PictureUpload] {
        let us = pictures.map { PictureUpload(hub: hub, thread: thread, key: $0.key, name: $0.name, mime: $0.mime, bytes: $0.bytes) }
        for u in us { u.taken = true; u.settle(.there); all.append(u) }
        return us
    }
    /// The message is taken back: its uploads end, and it with them.
    func stop(_ us: [PictureUpload]) { us.forEach(drop) }
    func release(_ us: [PictureUpload]) { all.removeAll { u in us.contains { $0 === u } } }
    /// Back in the draft: shown again, and dropped when it is taken out.
    func giveBack(_ us: [PictureUpload]) { us.forEach { $0.taken = false } }
    /// The hub no longer has it (a draft of days ago): from the start, under the same key.
    func again(_ u: PictureUpload) { if u.state == .there { u.state = .up; wake() } }

    private func find(_ thread: String, _ pictures: [Data]) -> [PictureUpload] {
        var left = all.filter { $0.hub == hub() && $0.thread == thread && !$0.taken }
        return pictures.enumerated().map { i, b in
            if let k = left.firstIndex(where: { $0.bytes == b }) { return left.remove(at: k) }
            let (ext, mime) = Self.kind(b), u = PictureUpload(hub: hub(), thread: thread, key: newKey(), name: Self.name(i, ext), mime: mime, bytes: b)
            all.append(u); return u
        }
    }
    private func drop(_ u: PictureUpload) {
        all.removeAll { $0 === u }; u.settle(.gone); u.task?.cancel()
        Task { _ = try? await line.post(u, 0, Data(), true) } // when it fails, the hub's own sweep takes it
    }
    private struct NotTaken: Error {}
    /// Until it is up, or another one is to go first; what is there stays at the hub, the next round asks for it.
    private func upload(_ u: PictureUpload) async {
        let size = u.bytes.count; var have = 0, asked = false
        while next() === u {
            do {
                // the first thing, and after each failure: how much is there
                let from = u.bytes.startIndex + have, body = asked ? u.bytes.subdata(in: from..<min(u.bytes.endIndex, from + piece)) : Data()
                let start = line.now(), r = try await line.post(u, have, body, false)
                guard u.state == .up else { return }
                // not now and not later (a hub or a thread without uploads, a proxy's limit), or an older hub in its place, which takes the piece for a whole file
                if (400...499).contains(r.status) && r.status != 408 && r.status != 429 || r.status == 200 && r.have == nil { u.settle(.refused); return }
                guard r.status == 200, let h = r.have, !asked || h > have else { throw NotTaken() }
                have = h; pause = 1
                if have >= size { u.settle(.there); return }
                if asked { piece = Int(min(Double(Self.most), max(Double(Self.least), Double(body.count) * Self.pieceSeconds / max(0.001, line.now() - start)))) }
                asked = true
            } catch {
                guard u.state == .up, u.hub == hub() else { return }
                piece = max(Self.least, piece / 2)
                await line.pause(pause); pause = min(Self.longestPause, pause * 2)
                if let i = all.firstIndex(where: { $0 === u }) { all.append(all.remove(at: i)) } // one that fails and fails does not stand in the way of the others
                return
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

/// How often a message whose pictures are at the hub is sent again while the hub is there and gives no answer that can be read; waiting for a line that is
/// gone is not one of these.
struct SendAgain {
    static let tries = 10
    private var tried = 1, pause = 1.0
    /// Seconds to wait before the next try, or nil: enough, it is "Not sent".
    mutating func next() -> Double? { if tried >= Self.tries { return nil }; tried += 1; defer { pause = min(15, pause * 2) }; return pause }
}

/// Messages with pictures, one behind the other in each thread: they keep their order. Texts behind them wait in the outbox, on disk (`busy`, Outbox.next).
@MainActor
final class SendLanes {
    private var jobs: [String: (id: Int, task: Task<Void, Never>)] = [:], count = 0
    private let ended: @MainActor () -> Void
    init(ended: @escaping @MainActor () -> Void) { self.ended = ended }
    var busy: Set<String> { Set(jobs.keys) }
    /// `take` runs at once, before anything waits: the draft lets its pictures go in the same moment.
    func add<T>(_ thread: String, take: @MainActor () -> T, send: @escaping @MainActor (T) async -> Void) {
        let taken = take(), before = jobs[thread]?.task; count += 1; let id = count
        jobs[thread] = (id, Task { await before?.value; await send(taken); if jobs[thread]?.id == id { jobs[thread] = nil; ended() } })
    }
}

/// The time iOS gives an app that is left or locked (about 30 s), while a sent message with pictures is on its way. Asked for at Send, given back when
/// none is left; when iOS says it is over, given back at once (an app that keeps it is ended).
@MainActor
final class AwakeTime {
    /// Asks for the time and answers how to give it back; what it is handed is called when the time is over.
    private let begin: @MainActor (_ over: @escaping @MainActor @Sendable () -> Void) -> @MainActor () -> Void
    private var end: (@MainActor () -> Void)?
    init(begin: @escaping @MainActor (_ over: @escaping @MainActor @Sendable () -> Void) -> @MainActor () -> Void) { self.begin = begin }
    func want(_ on: Bool) {
        if on { if end == nil { end = begin { [weak self] in self?.want(false) } } } else { let e = end; end = nil; e?() }
    }
}
