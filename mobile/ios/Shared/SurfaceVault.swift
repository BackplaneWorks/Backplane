import Foundation
import Security

// What the app hands its widget extension: where each paired hub is and the last picture of it. It is a Keychain item in an access group both targets sign with
// (`BPShared` in their Info.plists, `keychain-access-groups` in their entitlements). The App Store profiles allow every group of the team, so this needs no App Group and no
// change in the developer portal. Where the group is not granted (an unsigned build), nothing is shared and the widgets say to open the app.
struct SurfaceHub: Codable, Hashable, Identifiable {
    var key: String
    var name: String
    /// The hub's socket, its credential in the query. A secret: only ever in the Keychain.
    var socket: URL
    var id: String { key }
}
struct SurfaceShare: Codable, Equatable {
    var hubs: [SurfaceHub] = []
    /// The hub on show in the app.
    var current = ""
    /// Hubs the person is streaming from: nothing of theirs is drawn, whatever was remembered.
    var hidden: Set<String> = []
    var talk = "bub"
    var readback = true
    var lang = "auto"
}
enum SurfaceVault {
    static let group = Bundle.main.object(forInfoDictionaryKey: "BPShared") as? String ?? ""
    private static let service = "dev.backplane.surfaces"
    private static func query(_ account: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account, kSecAttrAccessGroup as String: group]
    }
    static func read<T: Decodable>(_ account: String, _: T.Type) -> T? {
        guard !group.isEmpty else { return nil }
        var q = query(account); q[kSecReturnData as String] = true; q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let d = out as? Data else { return nil }
        return try? JSONDecoder().decode(T.self, from: d)
    }
    @discardableResult static func write<T: Encodable>(_ account: String, _ value: T?) -> Bool {
        guard !group.isEmpty else { return false }
        guard let value else { return SecItemDelete(query(account) as CFDictionary) == errSecSuccess }
        guard let d = try? JSONEncoder().encode(value) else { return false }
        // read after the first unlock (a Lock Screen widget redraws while the phone is locked), and never on another device
        let body: [String: Any] = [kSecValueData as String: d, kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        var s = SecItemUpdate(query(account) as CFDictionary, body as CFDictionary)
        if s == errSecItemNotFound { s = SecItemAdd(query(account).merging(body) { a, _ in a } as CFDictionary, nil) }
        return s == errSecSuccess
    }

    /// The app's own list, which it knows without the Keychain; nil in the extension.
    nonisolated(unsafe) static var own: SurfaceShare?
    static var share: SurfaceShare { own ?? read("share", SurfaceShare.self) ?? SurfaceShare() }
    @discardableResult static func save(_ s: SurfaceShare) -> Bool { write("share", s) }
    static func remembered(_ hub: String) -> Glance? { read("glance." + hub, Glance.self) }
    static func remember(_ hub: String, _ g: Glance?) { write("glance." + hub, g) }
    static func forget(_ hub: String) { write("glance." + hub, Glance?.none); write("widgets." + hub, [HubWidget]?.none) }
    static func widgets(_ hub: String) -> [HubWidget] { read("widgets." + hub, [HubWidget].self) ?? [] }
    static func remember(_ hub: String, widgets: [HubWidget]) { write("widgets." + hub, widgets) }
}

/// The last widget press, visible for a minute. Stop confirmation belongs to this exact destination.
struct SurfaceNote: Codable, Hashable {
    var hub: String; var widget: String; var text: String; var bad: Bool; var at: Date; var stop: String
    func matches(_ id: String, hub key: String) -> Bool {
        widget == id && hub == key && at.timeIntervalSinceNow > -60
    }
    static func put(_ widget: String, _ text: String, bad: Bool, stop: String = "", hub: String) {
        SurfaceVault.write("note", SurfaceNote(hub: hub, widget: widget, text: text, bad: bad, at: .now, stop: stop))
    }
    static func of(_ widget: String, hub: String) -> SurfaceNote? {
        guard let note = SurfaceVault.read("note", SurfaceNote.self), note.matches(widget, hub: hub) else { return nil }
        return note
    }
    static func clear() { SurfaceVault.write("note", SurfaceNote?.none) }
}

/// Reading and acting on any paired hub, from the app or the extension, on hubs handed over in the vault.
enum SurfaceHubs {
    static func widgetThread(_ explicit: String, fallback: () async -> String) async throws -> String {
        if !explicit.isEmpty { return explicit }
        let target = await fallback()
        guard !target.isEmpty else { throw HubWire.Refused(message: Tr.k("surface.talk.nobody")) }
        return target
    }

    static func glance(_ h: SurfaceHub, hidden: Bool = false, seconds: Double = 6) async -> HubGlance {
        // the hub does the hiding, whether Streamer Mode is on there or a Focus is on here
        if let d = try? await HubWire.call(h.socket, "glance.get", SurfaceVault.focus.hide ? ["private": true] : [:], seconds: seconds), let g = try? JSONDecoder().decode(Glance.self, from: d) {
            if !g.streamer { SurfaceVault.remember(h.key, g) }
            return HubGlance(key: h.key, name: g.name.isEmpty ? h.name : g.name, glance: g, live: true)
        }
        // what it said before, unless the person is hiding it now
        let old = hidden || SurfaceVault.focus.hide ? nil : SurfaceVault.remembered(h.key)
        return HubGlance(key: h.key, name: (old?.name).flatMap { $0.isEmpty ? nil : $0 } ?? h.name, glance: old ?? Glance(), live: false)
    }
    static func overview(_ s: SurfaceShare = SurfaceVault.share, seconds: Double = 6) async -> Overview {
        let all = await withTaskGroup(of: (Int, HubGlance).self) { g in
            for (i, h) in s.hubs.enumerated() { g.addTask { (i, await glance(h, hidden: s.hidden.contains(h.key), seconds: seconds)) } }
            var out: [(Int, HubGlance)] = []; for await x in g { out.append(x) }; return out
        }
        // an address says as much as a name: while names are hidden, computers are numbered
        let veil = SurfaceVault.focus.hide
        return Overview(hubs: all.sorted { $0.0 < $1.0 }.map { i, g in
            guard veil || g.glance.streamer || s.hidden.contains(g.key) else { return g }
            var g = g; g.name = Tr.surface_computer(n: i + 1); return g
        })
    }
    /// The same, as the person's Focus leaves it: what the widgets and Siri show and say.
    static func focused() async -> Overview { await overview().through(SurfaceVault.focus) }
    static func hub(_ key: String) throws -> SurfaceHub {
        guard let h = SurfaceVault.share.hubs.first(where: { $0.key == key }) else { throw HubWire.Refused(message: Tr.k("surface.unpaired")) }
        return h
    }
    /// Answer a request. With `quick` the hub also checks that this is still the same request, and that it may be allowed in one tap.
    static func answer(_ hub: String, thread: String, ask: String, _ answer: String, quick: String? = nil) async throws {
        var p: [String: Any] = ["thread": thread, "ask": ask, "answer": answer]
        if let quick { p["quick"] = quick }
        _ = try await HubWire.call(try self.hub(hub).socket, "ask.answer", p)
    }
    static func stop(_ hub: String, thread: String) async throws { _ = try await HubWire.call(try self.hub(hub).socket, "turn.interrupt", ["thread": thread]) }
    /// Send words to a thread. `id` makes a retry the same message.
    static func send(_ hub: String, thread: String, _ text: String, id: String = UUID().uuidString) async throws {
        _ = try await HubWire.call(try self.hub(hub).socket, "message.send", ["thread": thread, "text": text, "clientId": id], seconds: 12)
    }
    /// The thread's answer to the message sent with `id`: what it has said since, and whether its turn is over.
    static func answer(_ hub: String, thread: String, to id: String) async throws -> (text: String, done: Bool) {
        let h = try self.hub(hub)
        let a = try ThreadPage(try await HubWire.call(h.socket, "thread.entries", ["thread": thread, "limit": 30])).answer(to: id)
        guard a.whole else { return (a.text, false) }
        let g = try JSONDecoder().decode(Glance.self, from: try await HubWire.call(h.socket, "glance.get"))
        return (a.text, !g.threads.contains { $0.thread == thread && $0.state == "running" })
    }
    /// Whether names are hidden there now; nil when it does not answer.
    static func streams(_ hub: String) async -> Bool? {
        guard let h = try? self.hub(hub), let d = try? await HubWire.call(h.socket, "glance.get", seconds: 6) else { return nil }
        return (try? JSONDecoder().decode(Glance.self, from: d))?.streamer
    }
    /// One look at a turn that is being read aloud (`HandsFree`): every message since the one sent with `id`, and the finished paragraphs of those not yet posted.
    struct Look {
        var posted: [(id: String, text: String)] = [], rows: [(id: String, text: String)]?
        /// The message sent with `id` is in the thread.
        var there = false
        /// No turn runs now. It is this one's end once two looks in a row say so: words sent into a running turn may end it and start the next.
        var over = false
        /// And it was stopped, not finished.
        var stopped = false
        /// The person wrote something else since, here or on another device.
        var cut = false
        /// The page itself said how the turn stands.
        fileprivate var told = false
        /// Every entry read, so the next look knows how far back it must reach.
        var ids: Set<String> = []
    }
    /// `known`: the ids of the last look, empty before the message was seen. `missed`: a look failed since. `begun`: something of the turn was seen.
    static func look(_ hub: String, thread: String, to id: String, known: Set<String>, missed: Bool, begun: Bool) async throws -> Look {
        let h = try self.hub(hub)
        func read() async throws -> Look {
            var page = try ThreadPage(try await HubWire.call(h.socket, "thread.entries", ["thread": thread, "limit": 30, "paras": 1])), all = page
            // more came than a page holds, in a long pause between two looks: back to what is known, so nothing is left out
            var left = !known.isEmpty || missed ? 12 : 0
            while left > 0, let before = page.next, !all.entries.contains(where: { $0.id == id || $0.id.map(known.contains) == true }) {
                page = try ThreadPage(try await HubWire.call(h.socket, "thread.entries", ["thread": thread, "limit": 30, "before": before]))
                all.entries = page.entries + all.entries; left -= 1
            }
            var out = Look(rows: all.paras?.map { ($0.id, $0.text) })
            out.there = !known.isEmpty || all.entries.contains { $0.id == id }
            guard out.there else { return out }
            out.ids = Set(all.entries.compactMap(\.id)).union([id])
            for e in all.since(id) where e.agentOnly != true {
                if e.kind == "user" { out.cut = true }
                if e.kind == "assistant", e.live != true, let i = e.id, let t = e.text, !t.isEmpty { out.posted.append((i, t)) }
            }
            // before the first word of an answer the turn may be the one before the message
            guard let turn = all.turn, begun || !out.posted.isEmpty else { return out }
            out.told = true; out.over = turn != "running"; out.stopped = turn == "interrupted"
            return out
        }
        let a = try await read()
        guard a.there, !a.cut, !a.told, begun || !a.posted.isEmpty else { return a }
        // a linked machine's thread, or an older hub: as `answer` asks it
        let g = try JSONDecoder().decode(Glance.self, from: try await HubWire.call(h.socket, "glance.get"))
        guard !g.threads.contains(where: { $0.thread == thread && $0.state == "running" }) else { return a }
        // its last message may have come between the two readings
        var b = try await read()
        b.over = true
        return b
    }
}
