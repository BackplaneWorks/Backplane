import Foundation

// One question to a hub over a socket of its own: for the widget extension, an App Intent run in the background, and a hub the app is not showing. The app's live
// socket stays DataClient's. The address (with its credential) comes from the vault or from the pairing; it is never logged.
enum HubWire {
    struct Refused: LocalizedError { var message: String; var errorDescription: String? { message } }
    private static let session: URLSession = {
        let c = URLSessionConfiguration.ephemeral
        c.timeoutIntervalForRequest = 8; c.waitsForConnectivity = false
        return URLSession(configuration: c)
    }()

    /// The reply's `result`, as JSON.
    static func call(_ socket: URL, _ method: String, _ params: [String: Any] = [:], seconds: Double = 8) async throws -> Data {
        guard var c = URLComponents(url: socket, resolvingAgainstBaseURL: false) else { throw URLError(.badURL) }
        let own: Set<String> = ["data", "enc", "z"]
        c.queryItems = (c.queryItems ?? []).filter { !own.contains($0.name) } + [URLQueryItem(name: "data", value: "1"), URLQueryItem(name: "enc", value: "json")]
        guard let url = c.url else { throw URLError(.badURL) }
        let message = try JSONSerialization.data(withJSONObject: ["id": 1, "m": method, "p": params] as [String: Any])
        let t = session.webSocketTask(with: url)
        t.maximumMessageSize = 4 << 20
        let timeout = Task { try? await Task.sleep(for: .seconds(seconds)); if !Task.isCancelled { t.cancel(with: .goingAway, reason: nil) } }
        defer { timeout.cancel(); t.cancel(with: .normalClosure, reason: nil) }
        t.resume()
        _ = try await t.receive() // the hub's hello
        try await t.send(.string(String(decoding: message, as: UTF8.self)))
        while true {
            let data: Data
            switch try await t.receive() {
            case .data(let bytes): data = bytes
            case .string(let text): data = Data(text.utf8)
            @unknown default: throw URLError(.cannotParseResponse)
            }
            if let out = try reply(data) { return out }
        }
    }
    /// The result in a frame that answers request 1; nil for any other frame.
    static func reply(_ frame: Data) throws -> Data? {
        guard let o = try JSONSerialization.jsonObject(with: frame) as? [String: Any], o["t"] as? String == "reply", o["id"] as? Int == 1 else { return nil }
        guard o["ok"] as? Bool == true else {
            throw Refused(message: (o["error"] as? String) ?? ((o["error"] as? [String: Any])?["message"] as? String) ?? "The hub refused")
        }
        return try JSONSerialization.data(withJSONObject: o["result"] ?? [:], options: [.fragmentsAllowed])
    }
}
