import AppIntents
import ActivityKit
import Foundation

// The Dynamic Island's content: the content-state the hub pushes (native/host/src/push/island.rs). Everything after `lines` is newer than the first app version
// that shipped this activity, so all of it is optional: a hub and an app of different ages still understand each other.
struct IslandAttributes: ActivityAttributes {
    // the hub this activity belongs to (Pairing.key): each paired hub keeps
    // its own, and only that hub pushes to it. "" on an activity started
    // before there was one per hub
    var hub: String = ""

    init(hub: String) { self.hub = hub }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        hub = try c.decodeIfPresent(String.self, forKey: .hub) ?? ""
    }

    private enum Keys: String, CodingKey { case hub }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(hub, forKey: .hub)
    }

    struct Line: Codable, Hashable {
        let thread: String
        let title: String
        var doing: String
        var project: String? = nil
        var bot: String? = nil
        var startedAt: Int? = nil
        var asks: Int? = nil
        /// Whose work it is: the bot, else the project.
        var owner: String { (bot ?? "").isEmpty ? project ?? "" : bot ?? "" }
    }

    struct ContentState: Codable, Hashable {
        var running: Int
        var startedAt: Int? = nil
        var approvalId: String? = nil
        var approvalText: String? = nil
        var quick: String? = nil
        var pending: Int? = nil
        var finishedAt: Int? = nil
        var headline: String
        var lines: [Line]
        var approvalThread: String? = nil
        var kind: String? = nil
        var tool: String? = nil
        /// What a yes can cost: "low", "high" or "reply". From an older hub, nil: then only `quick` says a tap is enough.
        var risk: String? = nil
        /// Streamer Mode: the hub sent no names and no request.
        var `private`: Bool? = nil
        /// What the finished thread said, in one line.
        var summary: String? = nil
        /// Set by this phone between a press and the hub's next word: "allow", "deny" or "stop" on its way, what became of it, and why it failed.
        var sending: String? = nil
        var sent: String? = nil
        var problem: String? = nil
        /// The thread whose Stop was pressed once: the card asks before the second press ends it.
        var asking: String? = nil
    }
}

extension IslandAttributes.ContentState {
    /// The picture the hub just gave, as its own push would say it (native/host/src/push/island.rs `state`); nil with nothing running or waiting.
    init?(_ g: Glance) {
        guard g.running + g.pending > 0 else { return nil }
        let a = g.asks.first, rows = g.threads.sorted { ($0.thread == a?.thread ? 0 : 1, $0.startedAt) < ($1.thread == a?.thread ? 0 : 1, $1.startedAt) }.prefix(3)
        self.init(running: g.running, startedAt: rows.first.flatMap { $0.startedAt > 0 ? $0.startedAt : nil }, approvalId: a?.id ?? "", approvalText: a?.text, quick: a?.quick, pending: g.pending,
                  headline: a == nil ? "Working" : a!.wantsReply ? "Has a question" : "Needs approval",
                  lines: rows.map { .init(thread: $0.thread, title: $0.title, doing: $0.doing.isEmpty ? "Working" : $0.doing, project: $0.project, bot: $0.bot, startedAt: $0.startedAt > 0 ? $0.startedAt : nil, asks: $0.asks) },
                  approvalThread: a?.thread, kind: a?.kind, tool: a?.tool, risk: a?.risk, private: g.streamer ? true : nil)
    }
}

/// A conversation by voice: what the phone is doing now. Local to this phone; no hub pushes to it.
struct VoiceAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        /// "listening", "thinking" or "speaking".
        var phase: String
        var since: Date
        /// What was heard or is being said; empty under Streamer Mode.
        var words: String = ""
    }
    var name: String
}

struct IslandDecision: LiveActivityIntent {
    static var title: LocalizedStringResource = "Review request"
    static var isDiscoverable: Bool { false }
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }

    @Parameter(title: "Hub") var hub: String
    @Parameter(title: "Thread") var thread: String
    @Parameter(title: "Request") var ask: String
    @Parameter(title: "Details") var detail: String
    @Parameter(title: "Allow") var allow: Bool

    // LiveActivityIntent executes in the app. Only the app has access to pairings.
    @MainActor static var answer: ((String, [String: String]) async -> Bool)?

    init() {}
    init(_ hub: String, _ thread: String, _ ask: String, _ detail: String, allow: Bool) {
        self.hub = hub
        self.thread = thread
        self.ask = ask
        self.detail = detail
        self.allow = allow
    }

    @MainActor func perform() async throws -> some IntentResult {
        var params = ["ask": ask, "thread": thread, "answer": allow ? "accept" : "decline"]
        // with `quick` the hub allows only the request this button was drawn for; a No needs no such check
        if allow || !detail.isEmpty { params["quick"] = detail }
        guard let dispatch = Self.answer, await dispatch(hub, params) else {
            throw URLError(.cannotConnectToHost)
        }
        return .result()
    }
}

/// Stop the agent the Live Activity shows, or the voice conversation.
struct IslandStop: LiveActivityIntent {
    static var title: LocalizedStringResource = "Stop running agent"
    static var isDiscoverable: Bool { false }
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Hub") var hub: String
    @Parameter(title: "Thread") var thread: String
    @Parameter(title: "Request") var step: String
    enum Step: String { case ask, stop, keep }
    @MainActor static var stop: ((String, String) async -> Bool)?
    @MainActor static var ask: ((String, String?) async -> Void)?
    init() {}
    init(_ hub: String, _ thread: String, _ step: Step) { self.hub = hub; self.thread = thread; self.step = step.rawValue }
    @MainActor func perform() async throws -> some IntentResult {
        guard step == Step.stop.rawValue else { await Self.ask?(hub, step == Step.ask.rawValue ? thread : nil); return .result() }
        guard let stop = Self.stop, await stop(hub, thread) else { throw URLError(.cannotConnectToHost) }
        return .result()
    }
}
struct VoiceEnd: LiveActivityIntent {
    static var title: LocalizedStringResource = "End voice conversation"
    static var isDiscoverable: Bool { false }
    @MainActor static var end: (() -> Void)?
    @MainActor func perform() async throws -> some IntentResult { Self.end?(); return .result() }
}
