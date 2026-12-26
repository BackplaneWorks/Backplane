import Foundation

// What a person needs at a glance, as the hub says it (`glance.get`, native/host/src/push/glance.rs). The Live Activity, the widgets, Siri, the Needs you strip and
// the car all read this one picture. Under Streamer Mode the hub sends it with every name and request already hidden.
struct Glance: Codable, Hashable {
    struct Row: Codable, Hashable, Identifiable {
        var thread = "", title = "", projectId = "", project = "", bot = "", state = "", doing = ""
        var startedAt = 0, at = 0, asks = 0
        /// When the hub last said this, once it no longer answers; 0 while it does. Then nothing about the row is known to go on, so no clock ticks.
        var seen = 0
        var id: String { thread }
        var running: Bool { state == "running" || (state == "needs" && startedAt > 0) }
        /// The bot's name, else the project's: whose work this is.
        var owner: String { bot.isEmpty ? project : bot }
        init(thread: String = "", title: String = "", project: String = "", bot: String = "", state: String = "", doing: String = "", startedAt: Int = 0, at: Int = 0, asks: Int = 0, projectId: String = "") {
            self.thread = thread; self.title = title; self.project = project; self.bot = bot; self.state = state; self.doing = doing
            self.startedAt = startedAt; self.at = at; self.asks = asks; self.projectId = projectId
        }
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: CodingKeys.self)
            thread = c.word(.thread); title = c.word(.title); projectId = c.word(.projectId); project = c.word(.project); bot = c.word(.bot); state = c.word(.state); doing = c.word(.doing)
            startedAt = c.number(.startedAt); at = c.number(.at); asks = c.number(.asks)
        }
    }
    struct Ask: Codable, Hashable, Identifiable {
        var id = "", thread = "", title = "", projectId = "", project = "", bot = "", kind = "", tool = "", text = "", risk = "high"
        /// The whole request, when it may be allowed in one tap outside the app. The hub decides, and checks it again when the answer comes.
        var quick: String?
        var at = 0
        var oneTap: Bool { risk == "low" && !(quick ?? "").isEmpty }
        /// What a driver may allow: a command or a file to read. A change to a file is judged by reading it, and the car cannot show it.
        var drivable: Bool { oneTap && (tool == "Bash" || tool == "Read") }
        var approval: Bool { kind == "approval" }
        /// Answered with words, not a yes.
        var wantsReply: Bool { kind == "question" || kind == "input" }
        init(id: String = "", thread: String = "", title: String = "", project: String = "", kind: String = "approval", tool: String = "", text: String = "", risk: String = "high", quick: String? = nil, at: Int = 0, bot: String = "", projectId: String = "") {
            self.projectId = projectId; self.id = id; self.thread = thread; self.title = title; self.project = project; self.kind = kind; self.tool = tool; self.text = text; self.risk = risk; self.quick = quick; self.at = at; self.bot = bot
        }
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: CodingKeys.self)
            id = c.word(.id); thread = c.word(.thread); title = c.word(.title); projectId = c.word(.projectId); project = c.word(.project); bot = c.word(.bot); kind = c.word(.kind); tool = c.word(.tool); text = c.word(.text)
            let r = c.word(.risk); risk = r.isEmpty ? "high" : r
            quick = try? c.decodeIfPresent(String.self, forKey: .quick); at = c.number(.at)
        }
    }
    struct Bub: Codable, Hashable { var bot = "", thread = "", name = "" }
    struct Pulse: Codable, Hashable, Identifiable { var id = "", title = ""; var running = 0, asks = 0 }

    var at = 0, running = 0, pending = 0
    /// The largest file the hub takes; 0 from a hub that does not say.
    var maxMb = 0
    /// The computer's own name; empty under Streamer Mode.
    var name = ""
    var streamer = false
    var bub: Bub?
    var threads: [Row] = [], recent: [Row] = []
    var asks: [Ask] = []
    var projects: [Pulse] = []

    /// The same picture from a hub that no longer answers.
    var last: Glance { var g = self; for i in g.threads.indices { g.threads[i].seen = max(1, at) }; return g }

    init() {}
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        at = c.number(.at); running = c.number(.running); pending = c.number(.pending); maxMb = c.number(.maxMb); name = c.word(.name); streamer = (try? c.decodeIfPresent(Bool.self, forKey: .streamer)) ?? false
        bub = try? c.decodeIfPresent(Bub.self, forKey: .bub)
        threads = (try? c.decodeIfPresent([Row].self, forKey: .threads)) ?? []; recent = (try? c.decodeIfPresent([Row].self, forKey: .recent)) ?? []
        asks = (try? c.decodeIfPresent([Ask].self, forKey: .asks)) ?? []; projects = (try? c.decodeIfPresent([Pulse].self, forKey: .projects)) ?? []
    }
}
extension KeyedDecodingContainer {
    func word(_ k: Key) -> String { ((try? decodeIfPresent(String.self, forKey: k)) ?? nil) ?? "" }
    func number(_ k: Key) -> Int { ((try? decodeIfPresent(Int.self, forKey: k)) ?? nil) ?? ((try? decodeIfPresent(Double.self, forKey: k)) ?? nil).map { Int($0) } ?? 0 }
}

/// One paired hub and the last picture of it. `live` is false when the hub did not answer and this is what it said before.
struct HubGlance: Codable, Hashable, Identifiable {
    var key: String
    var name: String
    var glance: Glance
    var live: Bool
    var id: String { key }
}

/// Every hub's picture together, in the order a person should hear of it.
struct Overview: Hashable {
    struct AskAt: Hashable, Identifiable { var hub: String; var hubName: String; var ask: Glance.Ask; var id: String { hub + "|" + ask.id } }
    struct RowAt: Hashable, Identifiable { var hub: String; var hubName: String; var row: Glance.Row; var id: String { hub + "|" + row.thread } }
    var hubs: [HubGlance]
    /// How many threads a Focus keeps out of this picture, and the projects it puts first (FocusFilter.swift).
    var filtered = 0
    var first: [String] = []

    var several: Bool { hubs.count > 1 }
    var streamer: Bool { hubs.contains { $0.glance.streamer } }
    var offline: Bool { !hubs.isEmpty && !hubs.contains { $0.live } }
    /// Requests of the hubs that answered: one remembered from an hour ago may be answered already.
    var asks: [AskAt] { hubs.filter(\.live).flatMap { h in h.glance.asks.map { AskAt(hub: h.key, hubName: h.name, ask: $0) } }.sorted { (late($0), $0.ask.at, $0.id) < (late($1), $1.ask.at, $1.id) } }
    private func late(_ a: AskAt) -> Int { first.isEmpty || first.contains(a.hub + "|" + a.ask.projectId) ? 0 : 1 }
    var threads: [RowAt] { hubs.flatMap { h in (h.live ? h.glance : h.glance.last).threads.map { RowAt(hub: h.key, hubName: h.name, row: $0) } } }
    var working: [RowAt] { threads.filter { $0.row.running && $0.row.asks == 0 } }
    var recent: [RowAt] { hubs.flatMap { h in h.glance.recent.map { RowAt(hub: h.key, hubName: h.name, row: $0) } }.sorted { ($0.row.at, $0.id) > ($1.row.at, $1.id) } }
    var projects: [(hub: String, hubName: String, project: Glance.Pulse)] { hubs.flatMap { h in h.glance.projects.map { (h.key, h.name, $0) } } }
    var runningCount: Int { hubs.filter(\.live).reduce(0) { $0 + $1.glance.running } }
    var pendingCount: Int { hubs.filter(\.live).reduce(0) { $0 + $1.glance.pending } }
}

/// Where a spoken or typed word goes when the person named nothing: Bub, the thread last active, or a project's newest thread.
enum TalkTarget: Equatable {
    case bub, last, project(String)
    init(_ raw: String) { self = raw == "last" ? .last : raw.hasPrefix("project:") ? .project(String(raw.dropFirst(8))) : .bub }
    var raw: String { switch self { case .bub: "bub"; case .last: "last"; case .project(let p): "project:" + p } }

    /// The thread, on the first hub that has one. Bub stands in when the choice has nowhere to go, so a press always reaches somebody.
    func resolve(_ o: Overview, preferred: String = "") -> (hub: String, thread: String, name: String)? {
        let hubs = o.hubs.sorted { ($0.key == preferred ? 0 : 1, $0.live ? 0 : 1) < ($1.key == preferred ? 0 : 1, $1.live ? 0 : 1) }
        let bub = hubs.lazy.compactMap { h in h.glance.bub.flatMap { $0.thread.isEmpty ? nil : (hub: h.key, thread: $0.thread, name: $0.name) } }.first
        let rows = hubs.flatMap { h in (h.glance.threads + h.glance.recent).map { (h.key, $0) } }.sorted { $0.1.at > $1.1.at }
        switch self {
        case .bub: return bub ?? rows.first.map { ($0.0, $0.1.thread, $0.1.title) }
        case .last: return rows.first.map { ($0.0, $0.1.thread, $0.1.title) } ?? bub
        case .project(let id): return rows.first { $0.1.projectId == id }.map { ($0.0, $0.1.thread, $0.1.title) } ?? bub
        }
    }
}

/// What is read aloud. Short, in the order that matters: what waits on the person, then what runs.
enum Briefing {
    static func status(_ o: Overview) -> String {
        if o.hubs.isEmpty { return Tr.k("surface.unpaired") }
        if o.offline { return Tr.k("surface.offline") }
        var out: [String] = []
        let asks = o.asks, working = o.working
        if o.pendingCount > 0 { out.append(Tr.surface_brief_waiting(n: o.pendingCount)) }
        if !o.streamer, let first = asks.first { out.append(Tr.surface_brief_first(title: spoken(first.ask.title))) }
        if o.runningCount > 0 { out.append(Tr.surface_brief_running(n: o.runningCount)) }
        if !o.streamer { for r in working.prefix(2) { out.append(Tr.surface_brief_thread(title: spoken(r.row.title), doing: Tr.t(r.row.doing.isEmpty ? "Working" : r.row.doing))) } }
        if out.isEmpty { out.append(Tr.k("surface.brief.idle")) }
        let away = o.hubs.filter { !$0.live }
        if !away.isEmpty { out.append(Tr.surface_brief_away(n: away.count)) }
        return out.joined(separator: " ")
    }
    /// A thread's answer, read aloud. A room hears it, so with names hidden only that it came is said.
    static func answer(_ text: String, hidden: Bool) -> String { hidden ? Tr.k("surface.siri.hidden") : spoken(text) }
    /// `driving`: what may be allowed in the car is less than on the phone.
    static func ask(_ a: Glance.Ask, streamer: Bool, driving: Bool = false) -> String {
        if streamer { return Tr.k("surface.ask.hidden") }
        let what = spoken(a.quick ?? a.text)
        if a.wantsReply { return Tr.surface_ask_question(title: spoken(a.title), text: what) }
        let base = Tr.surface_ask_says(title: spoken(a.title), text: what)
        return !a.approval || (driving ? a.drivable : a.oneTap) ? base : base + " " + Tr.k("surface.ask.risky")
    }

    /// Text as it should be said: no markdown, no code, no addresses or long ids, and no longer than a person will listen to.
    static func spoken(_ text: String, max: Int = Briefing.limit) -> String {
        let all = lines(text).joined(separator: " ")
        if all.count <= max { return all.hasSuffix(".") && !text.contains("\n") && !text.trimmingCharacters(in: .whitespaces).hasSuffix(".") ? String(all.dropLast()) : all }
        let cut = String(all.prefix(max))
        let end = cut.lastIndex { ends.contains($0) } ?? cut.lastIndex(of: " ") ?? cut.endIndex
        return String(cut[..<end]) + ". " + Tr.k("surface.say.more")
    }
    /// The most that is said of one answer, in characters, and the marks a longer one may be cut at.
    static let limit = 600, ends = ".!?。！？"
    /// What is said of each line that says anything, uncut. The lines of a text's start are the first lines of the whole text's.
    static func lines(_ text: String) -> [String] {
        var out: [String] = [], code = false
        for raw in text.components(separatedBy: .newlines) {
            var l = raw.trimmingCharacters(in: .whitespaces)
            if l.hasPrefix("```") { if !code { out.append(Tr.k("surface.say.code")) }; code.toggle(); continue }
            if code || l.isEmpty || l.hasPrefix("|") || l.allSatisfy({ "-=*_ ".contains($0) }) { continue }
            while let f = l.first, "#>".contains(f) { l.removeFirst(); l = l.trimmingCharacters(in: .whitespaces) }
            for m in ["- [ ] ", "- [x] ", "- ", "* ", "+ "] where l.hasPrefix(m) { l.removeFirst(m.count); break }
            l = l.replacingOccurrences(of: #"!?\[([^\]]*)\]\([^)]*\)"#, with: "$1", options: .regularExpression)
            l = l.replacingOccurrences(of: #"[a-z][a-z0-9+.-]*://\S+"#, with: Tr.k("surface.say.link"), options: .regularExpression)
            l = l.replacingOccurrences(of: #"\b[0-9a-f]{12,}\b"#, with: "", options: .regularExpression)
            l = l.replacingOccurrences(of: #"[*`~]|__"#, with: "", options: .regularExpression).trimmingCharacters(in: .whitespaces)
            if l.isEmpty { continue }
            if let e = l.last, !".!?:;。！？".contains(e) { l += "." }
            out.append(l)
        }
        return out
    }
}

/// The end of a thread, as `thread.entries` gives it. The hub keeps a sent message under the id the phone gave it.
struct ThreadPage: Decodable {
    struct Entry: Decodable { var id: String?; var kind: String?; var text: String?; var live: Bool?; var agentOnly: Bool? }
    struct Row: Decodable { var id: String; var text: String }
    var entries: [Entry]
    /// How the thread's turn stands ("running", "completed", "failed", "interrupted"), with `paras`.
    var turn: String?
    /// Where the page before this one ends.
    var next: String?
    /// The finished paragraphs of replies still being written, when they were asked for; nil from a hub that knows of none.
    var paras: [Row]?
    init(_ d: Data) throws { self = try JSONDecoder().decode(ThreadPage.self, from: d) }
    /// What the agent has said since that message, and whether those words are whole.
    func answer(to id: String) -> (text: String, whole: Bool) {
        guard let from = entries.lastIndex(where: { $0.id == id }) else { return ("", false) }
        guard let last = entries[(from + 1)...].last(where: { $0.kind == "assistant" && $0.text?.isEmpty == false }) else { return ("", false) }
        return (last.text ?? "", last.live != true)
    }
    /// The entries behind the message `id`, or all of them when it is on an older page.
    func since(_ id: String) -> ArraySlice<Entry> { entries.lastIndex { $0.id == id }.map { entries[($0 + 1)...] } ?? entries[...] }
}
