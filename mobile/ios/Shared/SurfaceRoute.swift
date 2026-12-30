import Foundation

/// A foreground alert with an open reply belongs to the writer until sent or dismissed.
struct ToastReply: Equatable {
    var writing = false
    func allowsDismissal(explicit: Bool, current: String?, original: String) -> Bool {
        current == original && (explicit || !writing)
    }
}

/// Where a surface outside the app asks it to go. The app takes it when it is ready (a cold launch included).
enum SurfaceRoute: Equatable {
    case talk(hub: String, thread: String), needs, widgets, open(String), compose, project(hub: String, id: String, title: String)
    /// `scheme://talk?hub=…&thread=…`, `scheme://needs`, `scheme://widgets`.
    init?(_ url: URL) {
        let q = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        func v(_ k: String) -> String { q.first { $0.name == k }?.value ?? "" }
        switch url.host() {
        case "talk": self = .talk(hub: v("hub"), thread: v("thread"))
        case "needs": self = .needs
        case "widgets": self = .widgets
        case "compose": self = .compose
        default: return nil
        }
    }
    static var scheme: String { Bundle.main.object(forInfoDictionaryKey: "BPScheme") as? String ?? "backplane" }
    static func url(_ host: String, _ q: [String: String] = [:]) -> URL {
        var c = URLComponents(); c.scheme = scheme; c.host = host
        if !q.isEmpty { c.queryItems = q.sorted { $0.key < $1.key }.map { URLQueryItem(name: $0.key, value: $0.value) } }
        return c.url!
    }
    /// The thread, at its request when `ask` is given: the app's own link for the Live Activity.
    static func thread(_ hub: String, _ thread: String, ask: String = "") -> URL { url("island", ask.isEmpty ? ["hub": hub, "thread": thread] : ["hub": hub, "thread": thread, "ask": ask]) }
}

extension Overview.RowAt {
    var destination: URL { SurfaceRoute.thread(hub, row.thread) }
}
