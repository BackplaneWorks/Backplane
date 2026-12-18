import AppIntents
import ActivityKit
import Foundation

// The Dynamic Island's content: exactly the "island" object
// src/mobile/notify emits, and the content-state the hub pushes.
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
        let doing: String
    }

    struct ContentState: Codable, Hashable {
        let running: Int
        var startedAt: Int? = nil
        var approvalId: String? = nil
        var approvalText: String? = nil
        var quick: String? = nil
        var pending: Int? = nil
        var finishedAt: Int? = nil
        let headline: String
        let lines: [Line]
    }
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
        let params = ["ask": ask, "thread": thread, "answer": allow ? "accept" : "decline", "quick": detail]
        guard let dispatch = Self.answer, await dispatch(hub, params) else {
            throw URLError(.cannotConnectToHost)
        }
        return .result()
    }
}
