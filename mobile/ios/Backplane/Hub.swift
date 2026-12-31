import Foundation

// A pairing link as the desktop shows it (http://host:3787/#token=abc)
// becomes the hub's socket address (ws://host:3787/ws?token=abc).
enum Pairing {

    static func token(_ link: String) -> String? {
        socket(link).flatMap { URLComponents(url: $0, resolvingAgainstBaseURL: false) }?.queryItems?.first { $0.name == "token" }?.value
    }

    // the hub's key: host:port, the same for every link to it
    static func key(_ link: String) -> String? {
        guard let u = socket(link), let host = u.host() else { return nil }
        let k = u.port.map { "\(host):\($0)" } ?? host
        // a Cloud Hub is one of several behind its Enterprise server's address: its id tells them apart
        return cloudId(link).map { k + "~" + $0 } ?? k
    }

    // A Cloud Hub's link (EnterpriseLogic.hubBase): the hub's whole surface lives under /v1/relay/hub/<id> on the person's Enterprise server,
    // which carries it to the hub and back. mount is that path ("" for a hub reached at its own address), cloudId the id in it.
    static func mount(_ link: String) -> String {
        var s = link.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.hasPrefix("backplane://") || s.hasPrefix(AppIdentity.scheme + "://") { return "" }
        if !s.contains("://") { s = "http://" + s }
        guard let path = URLComponents(string: s)?.path, path.hasPrefix(cloudPath) else { return "" }
        let id = path.dropFirst(cloudPath.count).prefix { $0 != "/" }.lowercased()
        return EnterpriseLogic.isUUID(id) ? cloudPath + id : ""
    }
    static func cloudId(_ link: String) -> String? { let m = mount(link); return m.isEmpty ? nil : String(m.dropFirst(cloudPath.count)) }
    private static let cloudPath = "/v1/relay/hub/"
    /// The mount of a socket address socket() made (its path without the final /ws).
    private static func mount(of socket: URL) -> String { let p = socket.path; return p.hasSuffix("/ws") ? String(p.dropLast(3)) : "" }

    // an HTTP address on the hub (its token along, unless token is false)
    static func http(_ link: String, path: String, query: [URLQueryItem] = [], token: Bool = true) -> URL? {
        guard let w = socket(link), var c = URLComponents(url: w, resolvingAgainstBaseURL: false) else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.path = mount(of: w) + path
        let q = (token ? (c.queryItems ?? []).filter { $0.name == "token" } : []) + query
        c.queryItems = q.isEmpty ? nil : q
        return c.url
    }

    static func socket(_ link: String) -> URL? {
        var s = link.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.isEmpty { return nil }
        if s.hasPrefix("backplane://") || s.hasPrefix(AppIdentity.scheme + "://") {
            guard let q = URLComponents(string: s)?.queryItems?.first(where: { $0.name == "url" })?.value else { return nil }
            s = q
        }
        if !s.contains("://") { s = "http://" + s }
        guard let u = URLComponents(string: s), let host = u.host, !host.isEmpty,
              let scheme = u.scheme?.lowercased(), ["http", "https", "ws", "wss"].contains(scheme) else { return nil }
        let fragment = URLComponents(string: "?" + (u.fragment ?? ""))?.queryItems ?? []
        let token = (fragment + (u.queryItems ?? [])).first { $0.name == "token" }?.value
        var w = URLComponents()
        w.scheme = scheme == "https" || scheme == "wss" ? "wss" : "ws"
        w.host = host
        w.port = u.port
        w.path = mount(link) + "/ws"
        if let token { w.queryItems = [URLQueryItem(name: "token", value: token)] }
        return w.url
    }
}

// Disposable invitation material is exchanged before AppModel changes its
// saved links. Failed/expired invites never replace a working pairing.
extension Pairing {
    final class NoPairRedirect: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) { completionHandler(nil) }
    }
    struct Invitation {
        let origin: URL
        let secret: String
        /// every address to try it at, the link's own first (HubList.routes)
        var routes: [String] = []
    }
    static func invitation(_ text: String) -> Invitation? {
        var raw = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.hasPrefix("backplane://") || raw.hasPrefix(AppIdentity.scheme + "://") { raw = URLComponents(string: raw)?.queryItems?.first(where: { $0.name == "url" })?.value ?? "" }
        guard var c = URLComponents(string: raw), ["https", "http"].contains(c.scheme), c.host != nil,
              c.user == nil, c.password == nil else { return nil }
        let f = URLComponents(string: "?" + (c.fragment ?? ""))?.queryItems ?? []
        guard let secret = f.first(where: { $0.name == "invite" || $0.name == "code" })?.value,
              secret.range(of: "^(?:[a-f0-9]{32}|[A-Z2-9]{8})$", options: .regularExpression) != nil else { return nil }
        c.path = ""; c.query = nil; c.fragment = nil
        guard let origin = c.url else { return nil }
        let own = origin.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        var routes = [own]
        for r in HubList.routes(raw) where !routes.contains(r) { routes.append(r) }
        return Invitation(origin: origin, secret: secret, routes: routes)
    }
    static func malformedInvitation(_ text: String) -> Bool {
        var raw = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.hasPrefix("backplane://") || raw.hasPrefix(AppIdentity.scheme + "://") { raw = URLComponents(string: raw)?.queryItems?.first(where: { $0.name == "url" })?.value ?? "" }
        let fragment = URLComponents(string: raw)?.fragment ?? ""
        let fields = URLComponents(string: "?" + fragment)?.queryItems ?? []
        return fields.contains { $0.name == "invite" || $0.name == "code" }
    }
    /// A short code on its own: it names no hub, and must not be taken for an address.
    static func bareCode(_ text: String) -> Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).range(of: "^[A-Z2-9]{4}[- ]?[A-Z2-9]{4}$", options: .regularExpression) != nil }
    static func codeLink(address: String, code: String) -> String? {
        let code = code.replacingOccurrences(of: " ", with: "").replacingOccurrences(of: "-", with: "").uppercased()
        guard code.range(of: "^[A-Z2-9]{8}$", options: .regularExpression) != nil,
              var c = URLComponents(string: address.contains("://") ? address : "http://" + address),
              ["http", "https"].contains(c.scheme), c.host != nil, c.user == nil, c.password == nil else { return nil }
        c.path = "/pair";c.query = nil;c.fragment = "code=" + code
        return c.string
    }
    static func message(_ error: String) -> String {
        switch error {
        case "wrong_code": "That code is not correct. Check it and try again."
        case "expired_code": "This invitation expired. Create another in Settings → Devices."
        case "used_code": "This invitation has already been used. Create a new one."
        case "revoked_code": "This invitation was revoked. Create a new one in Settings → Devices."
        case "rate_limited": "Too many attempts. Wait a minute and try again."
        case "storage_unavailable": "The hub could not save this pairing. Try again later."
        case "pairing_required": "Re-pair this device with a new invitation."
        default: "Hub unreachable. Check its address, LAN or tailnet connection."
        }
    }
    /// The invitation tried at each of its addresses in turn: one that cannot be reached gives way to the next; the first hub that answers decides
    /// (a refusal is final: the next address is the same hub, and every guess counts against its limit). The link kept names the address that answered.
    static func exchange(_ invite: Invitation, name: String) async throws -> String {
        let at = invite.routes.compactMap(URL.init(string:))
        var last: Error = NSError(domain: "BackplanePairing", code: 1, userInfo: [NSLocalizedDescriptionKey: message("hub_unreachable")])
        for origin in at.isEmpty ? [invite.origin] : at {
            do { return try await exchange(invite, at: origin, name: name) }
            catch let e as NSError where e.domain == NSURLErrorDomain { last = e }
        }
        throw last
    }
    private static func exchange(_ invite: Invitation, at origin: URL, name: String) async throws -> String {
        var request = URLRequest(url: origin.appendingPathComponent("auth/enroll"))
        request.httpMethod = "POST";request.timeoutInterval = 8
        request.setValue("Bearer " + invite.secret, forHTTPHeaderField: "Authorization")
        request.setValue("native", forHTTPHeaderField: "X-Backplane-Client")
        request.setValue(name.unicodeScalars.filter { $0.isASCII && $0.value >= 32 }.map(String.init).joined(), forHTTPHeaderField: "X-Backplane-Name")
        let config = URLSessionConfiguration.ephemeral
        config.httpShouldSetCookies = false;config.urlCache = nil
        let session = URLSession(configuration: config, delegate: NoPairRedirect(), delegateQueue: nil);defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: request)
        let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
        guard (response as? HTTPURLResponse)?.statusCode == 200, let token = json["token"] as? String,
              token.range(of: "^[a-f0-9]{32}$", options: .regularExpression) != nil else {
            throw NSError(domain: "BackplanePairing", code: 1, userInfo: [NSLocalizedDescriptionKey: message(json["error"] as? String ?? "hub_unreachable")])
        }
        return origin.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/")) + "/#token=" + token
    }
}

/// Spare only alerts known to come from another pairing. A hub may give a public
/// name different from the address used to pair, or no name at all.
struct HubAlerts {
    let hub: String
    private let others: Set<String>

    init(hub: String, links: [String]) {
        self.hub = hub
        let paired = Set(links.compactMap(Pairing.key))
        let here = paired.contains(hub) ? hub : (Pairing.key(hub) ?? hub)
        others = hub.isEmpty || paired.count < 2 ? [] : paired.subtracting([here])
    }
    private func elsewhere(_ info: [AnyHashable: Any]) -> Bool {
        guard !others.isEmpty, let source = info["hub"] as? String else { return false }
        return others.contains(source) || Pairing.key(source).map(others.contains) == true
    }
    func stale(_ info: [AnyHashable: Any], keeping keys: Set<String>) -> Bool {
        !elsewhere(info) && !keys.contains(info["key"] as? String ?? "")
    }
    func clears(_ info: [AnyHashable: Any], keys: Set<String>, ask: String = "", thread: String = "", all: Bool = false) -> Bool {
        guard !elsewhere(info) else { return false }
        let key = info["key"] as? String ?? ""
        return (all && !key.isEmpty) || keys.contains(key) || (!ask.isEmpty && info["ask"] as? String == ask)
            || (!thread.isEmpty && info["thread"] as? String == thread && (info["ask"] as? String ?? "").isEmpty)
    }
}
