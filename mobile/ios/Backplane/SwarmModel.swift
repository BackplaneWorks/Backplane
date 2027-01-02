import Foundation

// Swarms (docs/SWARM.md, Client data; feature `swarm`): a permanent room whose members are threads. The hub's data as typed values and the few
// decisions the phone makes from it, each a pure function (Foundation only).
// A swarm across linked machines (the hub's bots/xswarm.rs) is drawn in the hub's own words, the same on every client: a member elsewhere has a
// `machine` (its badge, `@Desk`, on its chip, posts and claims; a member here has none), `room.sync` says where the swarm runs and what is wrong
// or was just put right, a claim has its `line`, and the sheets offer the hub's `places` (This machine, then each linked one).

private extension KeyedDecodingContainer {
    func s(_ k: Key) -> String { (try? decode(String.self, forKey: k)) ?? "" }
    func n(_ k: Key) -> Int {
        if let v = try? decode(Int.self, forKey: k) { return v }
        if let d = try? decode(Double.self, forKey: k), d.isFinite { return Int(d) }
        return 0
    }
    func b(_ k: Key) -> Bool { (try? decode(Bool.self, forKey: k)) ?? false }
    func list(_ k: Key) -> [String] { (try? decode([String].self, forKey: k)) ?? [] }
}

/// A row of `swarm.list`.
struct DSwarmRow: Codable, Equatable, Hashable, Identifiable {
    var id: String; var name: String; var project: String; var goal: String; var state: String; var reason: String; var members: Int; var last: Int
    /// one across machines: where, in the hub's line ("2 on Desk", "home: Bench · offline"); "" for a swarm of this machine alone
    var spans = ""
    enum CodingKeys: String, CodingKey { case id, name, project, goal, state, reason, members, last, spans }
    init(id: String, name: String, project: String, state: String, members: Int = 0, last: Int = 0, spans: String = "") {
        self.id = id; self.name = name; self.project = project; goal = ""; self.state = state; reason = ""; self.members = members; self.last = last; self.spans = spans
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.s(.id); name = c.s(.name); project = c.s(.project); goal = c.s(.goal); state = c.s(.state); reason = c.s(.reason); members = c.n(.members); last = c.n(.last); spans = c.s(.spans)
    }
}
/// Where a member may run, as the hub words it: `value` is the machine's link ("" for this machine); one that does not answer has a `note` and is not `ok`.
struct DSwarmPlace: Decodable, Equatable, Hashable, Identifiable {
    var value = "", label = "", note = ""; var ok = true
    var id: String { value }
    enum CodingKeys: String, CodingKey { case value, label, note, ok }
    init(value: String, label: String, note: String = "", ok: Bool = true) { self.value = value; self.label = label; self.note = note; self.ok = ok }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); value = c.s(.value); label = c.s(.label); note = c.s(.note); ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true }
}
/// `room.sync` of a swarm across machines: `role` home (this machine orders the board) or replica (a copy of another machine's), `state` live,
/// reconnecting or offline, and the hub's two lines: `title` (where it runs) and `say` (what is wrong, or was just put right; `tone` warn or ok).
struct DSwarmSync: Decodable, Equatable {
    var role = "", state = "", title = "", say = "", tone = ""; var pending = 0
    enum CodingKeys: String, CodingKey { case role, state, title, say, tone, pending }
    init(state: String, title: String, say: String = "", tone: String = "") { self.state = state; self.title = title; self.say = say; self.tone = tone }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); role = c.s(.role); state = c.s(.state); title = c.s(.title); say = c.s(.say); tone = c.s(.tone); pending = c.n(.pending) }
}
struct DSwarmList: Decodable { var swarms: [DSwarmRow]
    /// where a new swarm's member may run (empty with no machine linked)
    var machines: [DSwarmPlace]
    enum CodingKeys: String, CodingKey { case swarms, machines }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); swarms = (try? c.decode([DSwarmRow].self, forKey: .swarms)) ?? []; machines = (try? c.decode([DSwarmPlace].self, forKey: .machines)) ?? [] } }

/// What opens the swarm screen.
struct DSwarmRoute: Hashable { var id: String; var name: String }

/// `swarm.get`'s room.
struct DSwarmRoom: Decodable, Equatable {
    var id = "", name = "", kind = "", project = "", goal = "", state = "", reason = "", by = ""
    /// a swarm across machines (nil for one that is not)
    var sync: DSwarmSync?
    /// where a member may be added (empty with no machine linked: no choice is shown)
    var places: [DSwarmPlace] = []
    enum CodingKeys: String, CodingKey { case id, name, kind, project, goal, state, reason, by, sync, places }
    init() {}
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.s(.id); name = c.s(.name); kind = c.s(.kind); project = c.s(.project); goal = c.s(.goal); state = c.s(.state); reason = c.s(.reason); by = c.s(.by)
        sync = try? c.decodeIfPresent(DSwarmSync.self, forKey: .sync); places = (try? c.decode([DSwarmPlace].self, forKey: .places)) ?? []
    }
}
struct DSwarmMember: Decodable, Equatable, Identifiable {
    var member = "", thread = "", name = "", color = "", provider = "", model = "", role = "", state = "", title = ""
    /// one on another machine: that machine's name ("" here), what is wrong with reaching it ("" while it answers), and the hub's sentence of it
    /// (its machine, the link's state, when it was last heard)
    var machine = "", reachSay = "", about = ""
    var id: String { member }
    enum CodingKeys: String, CodingKey { case member, thread, name, color, provider, model, role, state, title, machine, reachSay, about }
    init(member: String, thread: String, name: String, state: String, machine: String = "", reachSay: String = "") { self.member = member; self.thread = thread; self.name = name; self.state = state; self.machine = machine; self.reachSay = reachSay }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        member = c.s(.member); thread = c.s(.thread); name = c.s(.name); color = c.s(.color); provider = c.s(.provider); model = c.s(.model); role = c.s(.role); state = c.s(.state); title = c.s(.title)
        machine = c.s(.machine); reachSay = c.s(.reachSay); about = c.s(.about)
    }
}
struct DSwarmPost: Decodable, Equatable, Identifiable {
    var id = "", from = "", thread = "", color = "", text = "", reply = "", held = ""
    var tags: [String] = [], mentions: [String] = [], files: [String] = [], images: [String] = []
    var guardPost = false
    var at = 0
    var copy: [DCopyPiece]?   // its code to copy (the hub's `copy: [{text, cmd}]`, md/copy.rs); nil: Copyable.spans of the text
    /// its author's machine ("" for one here)
    var machine = ""
    /// made on a copy while the swarm's home is away: it waits to be sent, and says for which machine
    var pending = false, pendingSay = ""
    enum CodingKeys: String, CodingKey { case id, from, thread, color, text, tags, reply, mentions, files, images, guardPost = "guard", held, at, copy, machine, pending, pendingSay, links }
    /// what the hub calls the Backplane references of the text (RefLinks.swift)
    var links: [DNamedLink] = []
    init(id: String, from: String = "", text: String = "", tags: [String] = [], files: [String] = [], images: [String] = [], guardPost: Bool = false, held: String = "", machine: String = "", pending: Bool = false) {
        self.id = id; self.from = from; self.text = text; self.tags = tags; self.files = files; self.images = images; self.guardPost = guardPost; self.held = held; self.machine = machine; self.pending = pending
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.s(.id); from = c.s(.from); thread = c.s(.thread); color = c.s(.color); text = c.s(.text); reply = c.s(.reply); held = c.s(.held)
        tags = c.list(.tags); mentions = c.list(.mentions); files = c.list(.files); images = c.list(.images); guardPost = c.b(.guardPost); at = c.n(.at)
        copy = try? c.decode([DCopyPiece].self, forKey: .copy)
        machine = c.s(.machine); pending = c.b(.pending); pendingSay = c.s(.pendingSay)
        links = (try? c.decode([DNamedLink].self, forKey: .links)) ?? []
    }
}
struct DSwarmClaim: Decodable, Equatable {
    var post = "", thread = "", state = ""; var files: [String] = []
    /// a swarm across machines: the claim in one line ("held by critic@Desk", "waiting for builder"); `say` is set when its holder's machine is out of reach
    var line = "", say = ""
    enum CodingKeys: String, CodingKey { case post, thread, files, state, line, say }
    init(post: String, state: String, line: String = "", say: String = "") { self.post = post; self.state = state; self.line = line; self.say = say }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); post = c.s(.post); thread = c.s(.thread); state = c.s(.state); files = c.list(.files); line = c.s(.line); say = c.s(.say) }
}
/// `swarm.get`: the room, its members with their live state, the posts (oldest first; only those after `since` when it was given) and the open claims.
struct DSwarmBoard: Decodable, Equatable {
    var room = DSwarmRoom(); var members: [DSwarmMember] = []; var posts: [DSwarmPost] = []; var claims: [DSwarmClaim] = []
    enum CodingKeys: String, CodingKey { case room, members, posts, claims }
    init() {}
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        room = (try? c.decode(DSwarmRoom.self, forKey: .room)) ?? DSwarmRoom(); members = (try? c.decode([DSwarmMember].self, forKey: .members)) ?? []
        posts = (try? c.decode([DSwarmPost].self, forKey: .posts)) ?? []; claims = (try? c.decode([DSwarmClaim].self, forKey: .claims)) ?? []
    }
}
/// Independent of an action refusal, which a later board read must not clear.
struct SwarmFirstRead {
    private(set) var loaded = false
    private(set) var problem = ""

    mutating func received() { loaded = true; problem = "" }
    mutating func failed(_ reason: String) {
        if !loaded { problem = reason }
    }
}

struct DSwarmCreated: Decodable { var room: String
    enum CodingKeys: String, CodingKey { case room }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); room = c.s(.room) } }

/// One model a member may run (`models.list`: `{models:{provider:[{value,label,ok,why}]}}`).
struct DModelRow: Decodable, Equatable, Hashable {
    var value = "", label = "", why = ""; var ok = true
    enum CodingKeys: String, CodingKey { case value, label, ok, why }
    init(value: String, label: String = "", ok: Bool = true, why: String = "") { self.value = value; self.label = label.isEmpty ? value : label; self.ok = ok; self.why = why }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); value = c.s(.value); label = c.s(.label).isEmpty ? value : c.s(.label); ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true; why = c.s(.why) }
}
struct DModelsList: Decodable { var models: [String: [DModelRow]]
    enum CodingKeys: String, CodingKey { case models }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); models = (try? c.decode([String: [DModelRow]].self, forKey: .models)) ?? [:] } }

/// A member row of the New swarm sheet (and the Add member sheet).
struct DSwarmMemberDraft: Equatable, Identifiable {
    var id = UUID()
    var provider = ""; var model = ""; var role = ""
    /// the linked machine it is to run on (a place's `value`), "" for this machine
    var machine = ""
}

enum Swarm {
    static func canPost(_ text: String, images: Int) -> Bool {
        images > 0 || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    static let minMembers = 2, maxMembers = 128

    /// Whether a room link opens a swarm's board: the hub's `link.resolve` says so (`swarm`), or the swarm list here knows the room. The room
    /// list holds no swarm, so a swarm Bub linked to said "That room is not on this hub." (Dec 2026).
    static func opensBoard(swarm: Bool, room: String, known: [DSwarmRow]) -> Bool { swarm || known.contains(where: { $0.id == room }) }

    /// The rows a project's list shows: its swarms that are active or paused, in the hub's order (newest first).
    static func listed(_ rows: [DSwarmRow], project: String) -> [DSwarmRow] { rows.filter { $0.project == project && ($0.state == "active" || $0.state == "paused") } }
    /// The threads a project's list leaves out: a swarm's members (their `swarm` is the room).
    static func members<T>(_ threads: [T], swarm: (T) -> String, id: (T) -> String) -> Set<String> { Set(threads.filter { !swarm($0).isEmpty }.map(id)) }

    /// A re-read after `since` added to what is shown: new posts at the end, a post already shown replaced in place (a held mark may come later).
    static func merge(_ old: [DSwarmPost], _ new: [DSwarmPost]) -> [DSwarmPost] {
        // a post that waited for the swarm's home is listed again while it waits, and under its board id once it was sent
        if new.isEmpty && !old.contains(where: { $0.pending }) { return old }
        let kept = old.filter { !$0.pending }
        var out = kept; var at = Dictionary(kept.enumerated().map { ($0.element.id, $0.offset) }, uniquingKeysWith: { a, _ in a })
        for p in new { if let i = at[p.id] { out[i] = p } else { at[p.id] = out.count; out.append(p) } }
        return out
    }
    /// What `swarm.get {since}` is given: the newest post shown, "" for the whole board.
    static func since(_ posts: [DSwarmPost]) -> String { posts.last { !$0.pending }?.id ?? "" }

    /// The badge of a member that runs on another machine: `@<machine>`; nil for a member here (no badge is drawn).
    static func badge(_ machine: String) -> String? { machine.isEmpty ? nil : "@" + machine }
    /// Whether a post's author runs on a machine that does not answer now (its badge takes the warning colour).
    static func off(_ p: DSwarmPost, _ members: [DSwarmMember]) -> Bool { !p.thread.isEmpty && members.contains { $0.thread == p.thread && !$0.reachSay.isEmpty } }
    /// A claim's line in a swarm across machines, and whether its holder is out of reach; nil for a swarm of one machine (the plain waiting mark is drawn).
    static func claimLine(_ p: DSwarmPost, _ claims: [DSwarmClaim]) -> (line: String, off: Bool)? {
        guard let c = claims.first(where: { $0.post == p.id }), !c.line.isEmpty else { return nil }
        return (c.line, !c.say.isEmpty)
    }
    /// A place as its picker row says it: its label, with its note ("Desk · offline").
    static func placeLabel(_ p: DSwarmPlace) -> String { p.note.isEmpty ? p.label : p.label + " · " + p.note }
    /// The place a draft is on, as the picker's button says it: the first (This machine) when its machine is not among them.
    static func placeLabel(_ machine: String, _ places: [DSwarmPlace]) -> String { (places.first { $0.value == machine } ?? places.first).map(placeLabel) ?? "" }

    /// How a post is drawn: a synthesis set apart, the hub's own posts grey, a held post dimmed, else a member's or the person's.
    enum Look: Equatable { case synthesis, hub, held, plain }
    static func look(_ p: DSwarmPost) -> Look {
        if p.tags.contains("synthesis") { return .synthesis }
        if p.guardPost { return .hub }
        if !p.held.isEmpty || p.pending { return .held }
        return .plain
    }
    /// Whether a swarm post renders as the person's right-aligned user bubble (matching regular thread user messages).
    static func isUserBubble(_ p: DSwarmPost) -> Bool {
        !p.guardPost && !p.tags.contains("synthesis") && (p.from.isEmpty || (p.from == "you" && p.thread.isEmpty))
    }
    /// Whether a plain room post is from the person (`from` is "you" or empty).
    static func isRoomPostMine(_ from: String) -> Bool {
        from.isEmpty || from == "you"
    }
    /// A post's time in ms (the hub's room posts are stamped in seconds).
    static func ms(_ at: Int) -> Int { at > 0 && at < 100_000_000_000 ? at * 1000 : at }
    /// The tags shown as labels (synthesis is drawn by its box instead).
    static func labels(_ p: DSwarmPost) -> [String] { p.tags.filter { $0 != "synthesis" } }
    /// A claim's files are waiting when its open claim says so (a peer holds a lock on one of them).
    static func waiting(_ p: DSwarmPost, _ claims: [DSwarmClaim]) -> Bool { claims.contains { $0.post == p.id && $0.state == "waiting" } }
    /// The claim is still open (no `done` has answered it).
    static func open(_ p: DSwarmPost, _ claims: [DSwarmClaim]) -> Bool { claims.contains { $0.post == p.id } }

    /// The controls of the state line, as the desktop's room page offers them (present `roomPage.swarm.actions`): pause or resume, and stop; none once it ended.
    static func actions(_ state: String) -> [String] {
        switch state { case "active", "": ["pause", "stop"]; case "paused": ["resume", "stop"]; default: [] }
    }
    static func ended(_ state: String) -> Bool { state == "done" || state == "stopped" }
    /// Members may be added and removed while the swarm runs or is paused.
    static func canEditMembers(_ state: String, count: Int) -> (add: Bool, remove: Bool) {
        let live = !ended(state); return (live && count < maxMembers, live && count > 1)
    }

    /// Count of members that have not been removed.
    static func activeMemberCount(_ members: [DSwarmMember]) -> Int {
        members.filter { $0.state != "removed" }.count
    }
    /// Count of members currently working.
    static func workingMemberCount(_ members: [DSwarmMember]) -> Int {
        members.filter { $0.state == "working" }.count
    }
    /// Hide the horizontal member pill strip while the software keyboard is up so the board keeps >= 60% chat height on narrow screens.
    static func showMemberStrip(keyboardUp: Bool, memberCount: Int) -> Bool {
        !keyboardUp && memberCount > 0
    }
    /// Show the cross-machine sync strip inline when keyboard is down or whenever sync is degraded/warning.
    static func showSyncInline(_ sync: DSwarmSync?, keyboardUp: Bool) -> Bool {
        guard let sync else { return false }
        if sync.state != "live" || sync.tone == "warn" { return true }
        return !keyboardUp
    }
    /// Cap composer growth tighter while the keyboard is up so a long draft scrolls internally instead of letterboxing the feed.
    static func composerLineLimit(keyboardUp: Bool) -> ClosedRange<Int> {
        keyboardUp ? 1...4 : 1...6
    }
    /// Semantic tone for a swarm post tag pill (no wireframe borders).
    enum TagTone: Equatable { case claim, done, idea, critique, question, plain }
    static func tagTone(_ tag: String) -> TagTone {
        switch tag {
        case "claim": .claim
        case "done": .done
        case "idea": .idea
        case "critique": .critique
        case "question": .question
        default: .plain
        }
    }
    /// Whether the swarm header needs attention (paused or cross-machine sync degraded).
    static func needsAttention(state: String, sync: DSwarmSync?) -> Bool {
        if state == "paused" { return true }
        if let sync, sync.state != "live" || sync.tone == "warn" { return true }
        return false
    }
    /// Whether a string looks like an internal raw thread/member id that must never reach the screen.
    static func isRawId(_ s: String) -> Bool {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.hasPrefix("thread:") || t.hasPrefix("bot:")
    }
    /// Count of active (non-removed) members whose machine currently reports a reachability warning.
    static func unreachableMemberCount(_ members: [DSwarmMember]) -> Int {
        members.filter { $0.state != "removed" && !$0.reachSay.isEmpty }.count
    }
    /// Human-readable display name for a swarm member: avoids raw ids (`thread:sw1`, bare `m.thread`/`m.member`) and generic `"peer"` when role, title, model or provider is available.
    static func memberDisplayName(_ m: DSwarmMember) -> String {
        let name = m.name.trimmingCharacters(in: .whitespacesAndNewlines)
        let isMemberRaw = isRawId(name) || (!m.thread.isEmpty && name == m.thread) || (!m.member.isEmpty && name == m.member)
        if !name.isEmpty, !isMemberRaw, name.lowercased() != "peer" { return name }
        for candidate in [m.role, m.title, m.model, m.provider] {
            let c = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
            let cRaw = isRawId(c) || (!m.thread.isEmpty && c == m.thread) || (!m.member.isEmpty && c == m.member)
            if !c.isEmpty, !cRaw, c.lowercased() != "peer" { return c }
        }
        return (!name.isEmpty && !isMemberRaw) ? name : "Member"
    }
    /// Human-readable author name for a swarm post; returns `""` for the person's own posts (caller renders localized "you"), and never falls back to a raw id (`thread:sw1` or bare `post.thread`).
    static func authorDisplayName(_ post: DSwarmPost, members: [DSwarmMember]) -> String {
        let raw = post.from.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.isEmpty || (raw == "you" && post.thread.isEmpty) { return "" }
        let rawId = isRawId(raw) || (!post.thread.isEmpty && raw == post.thread)
        let needsLookup = rawId || raw.lowercased() == "peer"
        if needsLookup {
            if let m = members.first(where: { (!post.thread.isEmpty && $0.thread == post.thread) || $0.member == raw }) {
                return memberDisplayName(m)
            }
            return rawId ? "Member" : raw
        }
        return raw
    }
    /// Author bar colour CSS string: prefers `post.color`, else falls back to the matching member's colour (by thread, member id, or name).
    static func authorColor(_ post: DSwarmPost, members: [DSwarmMember]) -> String {
        if !post.color.isEmpty { return post.color }
        return members.first(where: {
            (!post.thread.isEmpty && $0.thread == post.thread)
                || (!post.from.isEmpty && ($0.member == post.from || $0.name == post.from))
        })?.color ?? ""
    }
    /// On folded Duo while typing (at standard text sizes), fold swarm state into the title row so chat keeps ~68% height instead of sitting at ~60.2%.
    static func foldStatusIntoTitle(barAtSide: Bool, typing: Bool, accessibility: Bool) -> Bool {
        barAtSide && typing && !accessibility
    }

    /// The providers a member may run on: those with a model the hub can run now, in name order (`models.list` is a map).
    static func providers(_ models: [String: [DModelRow]]) -> [String] { models.filter { $0.value.contains { $0.ok } }.keys.sorted() }
    /// Normalize short hyphenated version numbers (`5-6`, `4-5-1`) to dotted form (`5.6`, `4.5.1`) without touching dates (`-20251001`, `2025-08-07`).
    static func normalizeVersions(_ s: String) -> String {
        let low = s.lowercased()
        let bytes = Array(low.utf8)
        var out: [UInt8] = []
        out.reserveCapacity(bytes.count)
        let isDigit: (UInt8) -> Bool = { $0 >= 48 && $0 <= 57 }
        var i = 0
        while i < bytes.count {
            if bytes[i] == 45 && i > 0 && i + 1 < bytes.count && isDigit(bytes[i - 1]) && isDigit(bytes[i + 1]) {
                var l = i
                while l > 0 && isDigit(bytes[l - 1]) { l -= 1 }
                var r = i + 1
                while r < bytes.count && isDigit(bytes[r]) { r += 1 }
                let llen = i - l
                let rlen = r - (i + 1)
                var afterYear = false
                if l >= 2 && bytes[l - 1] == 45 {
                    var y = l - 1
                    while y > 0 && isDigit(bytes[y - 1]) { y -= 1 }
                    afterYear = (l - 1 - y) >= 4
                }
                if (1...3).contains(llen) && (1...3).contains(rlen) && !afterYear {
                    out.append(46)
                    i += 1
                    continue
                }
            }
            out.append(bytes[i])
            i += 1
        }
        return String(decoding: out, as: UTF8.self)
    }
    private static func containsModelWord(_ hay: String, _ w: Substring) -> Bool {
        if !w.contains(".") { return hay.contains(w) }
        let hb = Array(hay.utf8), wb = Array(w.utf8)
        guard !wb.isEmpty, wb.count <= hb.count else { return false }
        let isDigit: (UInt8) -> Bool = { $0 >= 48 && $0 <= 57 }
        let lb = isDigit(wb[0]), rb = isDigit(wb[wb.count - 1])
        let lastStart = hb.count - wb.count
        var i = 0
        while i <= lastStart {
            if hb[i] == wb[0] && hb[i..<(i + wb.count)].elementsEqual(wb) {
                let end = i + wb.count
                let okL = !lb || i == 0 || !isDigit(hb[i - 1])
                let okR = !rb || end == hb.count || !isDigit(hb[end])
                if okL && okR { return true }
            }
            i += 1
        }
        return false
    }
    /// Multi-word case-insensitive match across model id, label, and note fields (normalizing version hyphens and dots with digit boundaries).
    static func matchesModelQuery(_ query: String, fields: [String]) -> Bool {
        let normQ = normalizeVersions(query)
        let words = normQ.trimmingCharacters(in: .whitespacesAndNewlines).split(whereSeparator: { $0.isWhitespace })
        if words.isEmpty { return true }
        let hay = normalizeVersions(fields.joined(separator: " "))
        return words.allSatisfy { containsModelWord(hay, $0) }
    }
    /// Filter swarm model rows without truncation.
    static func filterModels(_ rows: [DModelRow], query: String) -> [DModelRow] {
        rows.filter { matchesModelQuery(query, fields: [$0.value, $0.label]) }
    }
    /// A new member row: the first provider, its default model.
    static func draft(_ models: [String: [DModelRow]], keeping member: DSwarmMemberDraft = DSwarmMemberDraft()) -> DSwarmMemberDraft {
        var row = member
        if row.provider.isEmpty { row.provider = providers(models).first ?? "" }
        return row
    }
    static func drafts(_ models: [String: [DModelRow]], keeping members: [DSwarmMemberDraft]) -> [DSwarmMemberDraft] {
        var rows = members.map { draft(models, keeping: $0) }
        while rows.count < minMembers { rows.append(draft(models)) }
        return rows
    }

    /// The sheet can send: a topic and from 2 to 128 members, each with a provider.
    static func canCreate(topic: String, members: [DSwarmMemberDraft]) -> Bool {
        !topic.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && (minMembers...maxMembers).contains(members.count) && members.allSatisfy { !$0.provider.isEmpty }
    }
    /// One member as `swarm.create` and `swarm.act add` take it: empty model and role left out.
    static func member(_ m: DSwarmMemberDraft) -> [String: String] {
        var o = ["provider": m.provider]
        let model = m.model.trimmingCharacters(in: .whitespaces), role = m.role.trimmingCharacters(in: .whitespacesAndNewlines)
        if !model.isEmpty { o["model"] = model }; if !role.isEmpty { o["role"] = role }
        if !m.machine.isEmpty { o["machine"] = m.machine }
        return o
    }
    /// `swarm.create`'s parameters; empty goal and seed left out.
    static func createParams(project: String, topic: String, goal: String, seed: String, members: [DSwarmMemberDraft]) -> [String: Any] {
        var p: [String: Any] = ["project": project, "topic": topic.trimmingCharacters(in: .whitespacesAndNewlines), "members": members.map(member)]
        let g = goal.trimmingCharacters(in: .whitespacesAndNewlines), s = seed.trimmingCharacters(in: .whitespacesAndNewlines)
        if !g.isEmpty { p["goal"] = g }; if !s.isEmpty { p["seed"] = s }
        return p
    }
}

// MARK: what a swarm wants of the person (the hub's present/swarm_need.rs): a sidebar swarm row's `need`, its line and the buttons that resolve it

/// One button of a need: `act` board (the swarm's page), open (the member's thread), or resume, raise, retry, move, signin (`swarm.act`).
/// `room` and `thread` carry the hub's prefix ("<hub>|<id>") as the row's own id has it; `thread` is empty for a swarm-wide act.
struct DSwarmNeedAct: Codable, Equatable, Hashable, Identifiable {
    var label = "", act = "", room = "", thread = ""
    var id: String { act + "\u{1f}" + thread }
    enum CodingKeys: String, CodingKey { case label, act, room, thread }
    init(label: String, act: String, room: String = "", thread: String = "") { self.label = label; self.act = act; self.room = room; self.thread = thread }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        label = c.s(.label); act = c.s(.act); room = c.s(.room); thread = c.s(.thread)
    }
}
/// A row's `need`: null on a swarm that wants nothing; a need with no line is none.
struct DSwarmNeed: Codable, Equatable, Hashable {
    var line = "", why = "", actions: [DSwarmNeedAct] = []
    enum CodingKeys: String, CodingKey { case line, why, actions }
    init(line: String, why: String, actions: [DSwarmNeedAct]) { self.line = line; self.why = why; self.actions = actions }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        line = c.s(.line); why = c.s(.why)
        // one malformed action drops itself, not the need
        actions = ((try? c.decode([Lenient<DSwarmNeedAct>].self, forKey: .actions)) ?? []).compactMap(\.value)
    }
    /// The row's `need`, forgivingly: absent, null, not an object or with no line is nil.
    static func of<K: CodingKey>(_ c: KeyedDecodingContainer<K>, _ k: K) -> DSwarmNeed? {
        guard let n = try? c.decodeIfPresent(DSwarmNeed.self, forKey: k), !n.line.isEmpty else { return nil }
        return n
    }
}
private struct Lenient<T: Decodable>: Decodable { var value: T?
    init(from d: Decoder) throws { value = try? T(from: d) } }

/// What a need's button does.
enum SwarmPress: Equatable {
    /// the swarm's page (what tapping the row does)
    case board(room: String)
    /// the member's thread
    case thread(String)
    /// `swarm.act` with these parameters
    case request([String: String])
}
/// Where `swarm.act`'s reply sends the person: `open` "account:<id>" (that account's sign-in) or "thread:<id>".
enum SwarmOpen: Equatable { case account(String), thread(String) }

extension Swarm {
    /// The acts that call `swarm.act`.
    static let requestActs: Set<String> = ["resume", "raise", "retry", "move", "signin"]
    /// A button's press: its room, or the row's when it has none. nil: an act this app does not know (not drawn), or one missing what it needs.
    static func press(_ a: DSwarmNeedAct, rowRoom: String) -> SwarmPress? {
        let room = a.room.isEmpty ? rowRoom : a.room
        switch a.act {
        case "board": return room.isEmpty ? nil : .board(room: room)
        case "open": return a.thread.isEmpty ? nil : .thread(a.thread)
        case let x where requestActs.contains(x):
            guard !room.isEmpty else { return nil }
            var p = ["room": room, "action": x]; if !a.thread.isEmpty { p["thread"] = a.thread }
            return .request(p)
        default: return nil
        }
    }
    /// The buttons a need draws: those with a known press.
    static func buttons(_ n: DSwarmNeed, rowRoom: String) -> [DSwarmNeedAct] { n.actions.filter { press($0, rowRoom: rowRoom) != nil && !$0.label.isEmpty } }
    /// The reply's `open`. A thread id comes bare from the hub that holds the swarm: it gets the room's hub prefix back ("<hub>|"), as the row's ids have it.
    static func opened(_ open: String, room: String) -> SwarmOpen? {
        if open.hasPrefix("account:") { let id = String(open.dropFirst(8)); return id.isEmpty ? nil : .account(id) }
        if open.hasPrefix("thread:") {
            let id = String(open.dropFirst(7)); guard !id.isEmpty else { return nil }
            if id.contains("|") { return .thread(id) }
            let hub = room.lastIndex(of: "|").map { String(room[...$0]) } ?? ""
            return .thread(hub + id)
        }
        return nil
    }
}
/// `swarm.act`'s reply as a need's press reads it.
struct DSwarmActReply: Decodable { var open: String
    enum CodingKeys: String, CodingKey { case open }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); open = c.s(.open) } }
