import Foundation

/// A recording's way to the hub (docs/voice.md; the window's voice_up.rs and Android's VoiceUpload.kt are the same loop). Each request carries all the
/// sound that waits, so on a line where a request takes longer than the sound in it the next one is larger instead of later. `at` says where its sound
/// begins, in bytes since the start: a hub that knows it skips what it has and answers how much that is ("ok 6400"), so a request that broke is sent
/// again and nothing is heard twice. An older hub answers "ok": there a request that broke half way is not sent again (it may have been heard) and
/// counts as lost.
@MainActor
final class VoiceUpload {
    /// A request goes once this much waits: 200 ms of 16 kHz mono s16le.
    static let piece = 6400
    /// The most in one request, 10 s of sound (every hub takes 4 MB).
    static let batch = 320_000
    /// The most in the last request, 1 s: the hub is told to stop as it starts, and gives what comes after that only a few seconds.
    static let last = 32_000
    /// Unsent sound shorter than this, when the hub itself ended the session, is what was on its way at that moment.
    static let onItsWay = last

    enum Answer {
        /// `has`: how much sound the hub says it has; nil from an older hub
        case got(status: Int, has: Int?)
        /// `sent`: the hub may have heard some or all of it
        case broke(sent: Bool)
    }
    /// How long requests that fail are tried again; after how long with no way through nobody hears the microphone; the pause between tries; how long the
    /// end waits for the hub's address.
    struct Patience { var last = 30.0, deaf = 5.0, again = 0.25, address = 8.0 }

    private let post: @MainActor (_ query: String, _ body: Data) async -> Answer
    /// Runs once, after the recording's end: as the last request starts, or when it never comes to that. Nil: the hub knows.
    var tell: (@MainActor () async -> Void)?
    private let off: @MainActor () -> Void
    private let done: @MainActor (_ lost: Int, _ over: Bool) -> Void
    private let patience: Patience
    private var held = Data()
    private(set) var ended = false
    private var addressed = false, closed = false, told = false
    private var waiter: CheckedContinuation<Void, Never>?, nap = 0

    /// `off`: nothing got through for `deaf`. `done`: how much sound never arrived, as far as this side can know, and whether the hub said the session is
    /// over; `tell` comes after it.
    init(patience: Patience = Patience(), post: @escaping @MainActor (String, Data) async -> Answer, tell: (@MainActor () async -> Void)?,
         off: @escaping @MainActor () -> Void, done: @escaping @MainActor (Int, Bool) -> Void) {
        self.patience = patience; self.post = post; self.tell = tell; self.off = off; self.done = done
    }
    func start() { task = Task { let (lost, over) = await send(); if !dropped { done(lost, over) }; await tellOnce() } }
    func add(_ d: Data) { guard !ended, !closed else { return }; held.append(d); wake() }
    /// The recorder ended: what waits still goes.
    func end() { ended = true; wake() }
    /// The hub said where the sound goes (`post` knows it).
    func address() { addressed = true; wake() }
    /// The hub ended the session: nothing more goes.
    func close() { closed = true; wake() }
    /// Nobody waits for it any more (its connection is gone, or another recording took its place after its session ended): nothing more goes, the request
    /// in flight is broken off, and it says nothing.
    func drop() { dropped = true; close(); task?.cancel() }
    private(set) var dropped = false
    private var task: Task<Void, Never>?

    private func tellOnce() async { if !told, !dropped { told = true; await tell?() } }
    private func wake() { let w = waiter; waiter = nil; w?.resume() }
    /// Until something happened, at most `s` seconds.
    private func rest(_ s: Double) async {
        nap += 1; let n = nap
        await withCheckedContinuation { k in
            waiter = k
            Task { try? await Task.sleep(nanoseconds: UInt64(s * 1e9)); if nap == n { wake() } }
        }
    }
    private func left(over: Bool) -> Int { over && !ended && held.count < Self.onItsWay ? 0 : held.count }
    private func took(_ n: Int) { held = Data(held.dropFirst(n)) }
    private func now() -> Double { ProcessInfo.processInfo.systemUptime }

    private func send() async -> (lost: Int, over: Bool) {
        var until: Double?
        while !addressed {
            if closed { return (0, false) } // the hub started no session, and says why itself
            if ended { let t = until ?? now() + patience.address; until = t; if now() >= t { return (0, false) } }
            await rest(ended ? min(patience.address, 0.1) : 1)
        }
        // `base`: how much the hub has (or was given up). `unsure`: this much was sent and no answer came, by a hub that has not shown yet whether it
        // counts: it is asked before anything goes again. `broke`: since when requests fail
        var base = 0, lost = 0, counts = false, unsure: Int?, broke: Double?
        while true {
            while !closed, !ended, held.count < Self.piece { await rest(1) }
            if closed { return (lost + left(over: true), false) }
            let n = held.count, last = ended && n <= Self.last + 1
            let body = Data(held.prefix(last ? n : min(Self.batch, ended ? n - Self.last : n) & ~1))
            var failed = false
            if last, unsure == nil { await tellOnce() }
            let asked = unsure != nil
            switch await post("&at=\(base)" + (last && !asked ? "&end=1" : ""), asked ? Data() : body) {
            case .got(200, let has?):
                counts = true; unsure = nil
                let n = asked ? 0 : max(0, min(has - base, body.count)); took(n); base += n
                if last, !asked, n == body.count { return (lost, false) }
                // an answer that takes nothing: as a request that failed, never at once again
                if n > 0 || asked { broke = nil } else { failed = true }
            case .got(200, nil):
                broke = nil
                let n = unsure ?? body.count
                if asked { lost += n; unsure = nil }
                took(n); base += n
                if last, !asked { return (lost, false) }
            case .got(let status, let has):
                took(max(0, min((has ?? 0) - base, held.count)))
                return (lost + left(over: status == 404 || status == 409), status == 404)
            case .broke(let sent):
                if sent, !counts, !asked { unsure = body.count }
                failed = true
            }
            if failed {
                let t = broke ?? now(); broke = t
                if now() - t > patience.deaf, !dropped { off() }
                if now() - t > patience.last { return (lost + left(over: false), false) }
                if !closed { await rest(patience.again) }
            }
        }
    }
}

/// A lost connection turns the microphone off, and the same button then starts. A press just after that was meant to stop: it is taken once, so nothing
/// is recorded that nobody asked for and the note about the lost words stays.
struct LateStop {
    /// Seconds: longer than it takes to press what was seen, shorter than to read the note and start again.
    static let within = 1.0
    private var thread = "", at = -Double.infinity
    mutating func off(_ t: String, now: Double) { thread = t; at = now }
    mutating func takes(_ t: String, now: Double) -> Bool {
        guard t == thread, now - at < Self.within else { return false }
        at = -.infinity; return true
    }
}

/// The voice session the hub has for this phone, as the views it pushes say. Always-on starts again only when there is none and no last words are on their
/// way: the stop those bring with them would end the new session, and the hub refuses a second one beside the first. The end of a session whose connection
/// is gone is pushed to nobody: after a reconnect the phone asks (`ask`) until that thread's view is off.
struct HubSession {
    private var thread: String?, lost = false
    mutating func view(_ t: String, on: Bool) { if on { thread = t; lost = false } else if thread == t { thread = nil } }
    /// The connection is gone; the hub ends the session a moment later.
    mutating func gone() { lost = true }
    /// The thread whose view to ask for: its session began on a connection that is gone.
    var ask: String? { lost ? thread : nil }
    /// The answer.
    mutating func asked(_ t: String, on: Bool) { if !on, ask == t { thread = nil } }
    func free(sending: Bool) -> Bool { !sending && thread == nil }
    /// Back on a new connection: a hub that has not noticed the end of the old one keeps its session, which hears nobody and refuses every other.
    /// `post`: an empty request to that session's own address, true when it is still there. So only the phone's own is ever stopped, and with the
    /// end mark the hub does not wait for more sound. The position is past any recording: a session that is over answers a lower one "ok".
    @MainActor static func endOld(post: (String) async -> Bool, stop: () async -> Void) async { if await post("&at=4000000000") { await stop(); _ = await post("&at=4000000000&end=1") } }
}
