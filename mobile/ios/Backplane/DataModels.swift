import Foundation

// docs/PHONE-DATA.md (data/1): the plain data the hub sends, as typed values. Decoding is forgiving (a missing field is empty, an extra one ignored)
// so a hub that grows a field never breaks an older phone; everything here is also what the disk cache stores.

extension KeyedDecodingContainer {
    func str(_ k: Key) -> String { (try? decodeIfPresent(String.self, forKey: k)) ?? "" }
    func int(_ k: Key) -> Int {
        if let v = try? decodeIfPresent(Int.self, forKey: k) { return v }
        if let d = try? decodeIfPresent(Double.self, forKey: k), d.isFinite { return Int(d) }
        return 0
    }
    func bool(_ k: Key) -> Bool { (try? decodeIfPresent(Bool.self, forKey: k)) ?? false }
}

struct DOption: Codable, Equatable, Identifiable {
    var id: String
    var label: String
    var description: String = ""
    var authAction: String = ""
    enum CodingKeys: String, CodingKey { case id, label, description, authAction }
    init(id: String, label: String, description: String = "", authAction: String = "") { self.id = id; self.label = label; self.description = description; self.authAction = authAction }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); id = c.str(.id); label = c.str(.label).isEmpty ? c.str(.id) : c.str(.label); description = c.str(.description); authAction = c.str(.authAction) }
}

struct DTool: Codable, Equatable {
    var name: String
    var summary: String
    var state: String   // running | done | failed
    var sub: String = ""    // an Agent call's subagent (feature subview): `thread.sub {thread, key: sub}` opens its view
    var result: String = "" // a subagent's tool call: its result (in a subagent's view)
    enum CodingKeys: String, CodingKey { case name, summary, state, sub, result }
    init(name: String, summary: String, state: String) { self.name = name; self.summary = summary; self.state = state }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); name = c.str(.name); summary = c.str(.summary); state = c.str(.state); sub = c.str(.sub); result = c.str(.result) }
}

struct DAsk: Codable, Equatable {
    var id: String
    var state: String   // open | answered
    var kind: String = ""
    var head: String = ""
    var question: String
    var options: [DOption]
    var answered: String?
    var revise: Bool = false
    var multi: Bool = false
    var allowOther: Bool = false
    var authAction: String = ""
    var authServer: String = ""
    var isOpen: Bool { state == "open" }
    enum CodingKeys: String, CodingKey { case id, state, kind, head, question, options, answered, revise, multi, allowOther, authAction, authServer }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.str(.id); state = c.str(.state); kind = c.str(.kind); head = c.str(.head); question = c.str(.question)
        options = (try? c.decode([DOption].self, forKey: .options)) ?? []
        answered = try? c.decode(String.self, forKey: .answered)
        revise = c.bool(.revise)
        multi = c.bool(.multi)
        authAction = c.str(.authAction)
        authServer = c.str(.authServer)
        allowOther = c.bool(.allowOther)
    }
}

struct DPlanMode: Codable, Equatable, Hashable {
    var phase: String = "off"       // off | armed | planning | pending | executing
    var interaction: String = "default"
    var once: Bool = false
    var scope: String = "off"       // off | once | always
    var label: String = ""
    var pending: Bool = false
    var executing: Bool = false

    enum Target: String, CaseIterable, Equatable {
        case off, once, always
    }

    var isActive: Bool { !phase.isEmpty && phase != "off" }

    static func effective(for thread: DThread?) -> DPlanMode? {
        guard let thread else { return nil }
        if let m = thread.planMode { return m }
        if thread.provider == "claude" { return DPlanMode() }
        return nil
    }

    static func nextCycle(for mode: DPlanMode) -> Target {
        switch mode.phase {
        case "off", "": return .once
        case "armed", "planning": return mode.scope == "once" ? .always : .off
        default: return .off
        }
    }

    enum CodingKeys: String, CodingKey { case phase, interaction, once, scope, label, pending, executing }
    init(phase: String = "off", interaction: String = "default", once: Bool = false, scope: String = "off", label: String = "", pending: Bool = false, executing: Bool = false) {
        self.phase = phase; self.interaction = interaction; self.once = once; self.scope = scope; self.label = label; self.pending = pending; self.executing = executing
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        let ph = c.str(.phase); phase = ph.isEmpty ? "off" : ph
        let ia = c.str(.interaction); interaction = ia.isEmpty ? "default" : ia
        once = c.bool(.once)
        let sc = c.str(.scope); scope = sc.isEmpty ? "off" : sc
        label = c.str(.label); pending = c.bool(.pending); executing = c.bool(.executing)
    }
}

/// A file sent with a message (the composer's Choose a file): uploaded to the hub first (`POST /attach`), then told to the agent as an
/// `[attachment: <path>]` line under the words, the desktop's way; the hub lists them back on the entry as `attached` (data/1).
struct DAttachedFile: Codable, Equatable, Hashable {
    var name: String
    var path: String
    /// The text sent: the words, then a blank line and one line per file (just the lines when there are no words).
    static func join(_ text: String, _ files: [DAttachedFile]) -> String {
        guard !files.isEmpty else { return text }
        let words = text.replacingOccurrences(of: "\\s+$", with: "", options: .regularExpression)
        return words + (words.isEmpty ? "" : "\n\n") + files.map { "[attachment: \($0.path)]" }.joined(separator: "\n")
    }
}
struct DAttachment: Codable, Equatable, Identifiable {
    var id: String
    var name: String
    var mime: String
    var bytes: Int
    enum CodingKeys: String, CodingKey { case id, name, mime, bytes }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); id = c.str(.id); name = c.str(.name); mime = c.str(.mime); bytes = c.int(.bytes) }
}

struct DEntry: Codable, Equatable, Identifiable {
    var id: String
    var kind: String    // user | assistant | tool | ask | note | step
    var text: String
    var at: Int
    var label: String = ""   // a design step: what changed; a note: its name
    var tone: String = ""    // a note: error, info…
    var card: String = ""    // a note drawn as a card (data/1 `card`): "review" is a code review sent from the Diff page (DataReviewNote)
    var folds = false        // a note that is a thought (data/1 `folds`): drawn folded to its first line, a tap opens the whole of it
    var clientId: String?
    var replaces: String?   // the final entry that ends a stream names the live entry it replaces
    var live: Bool
    var agentOnly = false   // a message only the agent reads (data/1 `agentOnly`): never shown
    var tool: DTool?
    var ask: DAsk?
    var term: DTermInfo?   // a chat terminal (feature `terms`, kind "term")
    var handoff: DHandoff?   // a `/give` received (kind "handoff"): its card
    var push: DPush?         // mailroom push notification card (data/1 `push`)
    var launched: [DLaunchedThread] = []   // threads kicked off by `thread_launch` in this turn (data/1 `launched`)
    var attachments: [DAttachment] = []
    var images: [String] = []   // the images a reply names (feature replyImages): drawn where they are named, read with message.image
    var replyTo: DReplyTo?   // the person's reply to a message (data/1 `replyTo`): the chip over the bubble
    var voice: DVoiceMark?   // spoken (data/1 `voice`): the mic on the bubble, the engine and its confidence
    var restore: DRestore?   // the person's message: the snapshot before the turn it started (data/1 `restore`): Restore to before this
    var copy: [DCopyPiece]?   // what to copy in it, as the hub lists it (`copy: [{text, cmd}]`, md/copy.rs); nil: the phone's own rules (Copyable)
    var h: String = ""        // content hash for thread.open / sub.d resume (docs/PHONE-DATA.md, Phase 1)
    var queued = false        // queued for an away home machine (docs/PHONE-DATA.md, The home)
    var files: [DFileLink] = []   // the files a reply names that the hub serves (feature fileLinks): a tap on one downloads it (FileFetch.swift, DataDownloads.swift)
    var refs: [DWordRef] = []         // the person's message: its resolved words (data/1 `refs`), each drawn as a pill in the word's place (feature skillrefs)
    var links: [DNamedLink] = []      // what the hub calls the Backplane references of the text (data/1 `links`): shown in the id's place (RefLinks.swift)
    var imageEntry = ""               // what `message.image` is asked with for a message of a linked machine; "": its id
    // phone-only, never on the wire: a message sent and not yet confirmed, or one the hub refused
    var sending = false
    var failed = false
    var localImages: [Data] = []   // the pictures of a message this phone is sending (JPEG), shown before the hub has them
    var attached: [DAttachedFile] = []   // the files (not pictures) a person's message carries (data/1 `attached`): chips in the bubble
    var replyParam: [String: String]?   // the `replyTo {id, text}` a message this phone is sending carries (feature `reply`), for Retry
    enum CodingKeys: String, CodingKey { case id, kind, text, at, label, tone, card, folds, clientId, replaces, live, agentOnly, tool, ask, term, handoff, push, launched, attachments, images, replyTo, voice, copy, restore, h, queued, files, attached, refs, links, imageEntry }
    init(id: String, kind: String, text: String, at: Int, clientId: String? = nil, live: Bool = false) {
        self.id = id; self.kind = kind; self.text = text; self.at = at; self.clientId = clientId; self.live = live
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.str(.id); kind = c.str(.kind); text = c.str(.text); at = c.int(.at); label = c.str(.label); tone = c.str(.tone); card = c.str(.card); folds = c.bool(.folds)
        clientId = try? c.decode(String.self, forKey: .clientId)
        replaces = try? c.decode(String.self, forKey: .replaces)
        live = c.bool(.live)
        agentOnly = c.bool(.agentOnly)
        tool = try? c.decode(DTool.self, forKey: .tool)
        ask = try? c.decode(DAsk.self, forKey: .ask)
        term = try? c.decode(DTermInfo.self, forKey: .term)
        handoff = try? c.decode(DHandoff.self, forKey: .handoff)
        push = try? c.decode(DPush.self, forKey: .push)
        launched = DLaunchedThread.dedupe((try? c.decode([DLaunchedThread].self, forKey: .launched)) ?? [])
        attachments = (try? c.decode([DAttachment].self, forKey: .attachments)) ?? []
        attached = (try? c.decode([DAttachedFile].self, forKey: .attached)) ?? []
        images = (try? c.decode([String].self, forKey: .images)) ?? []
        replyTo = try? c.decode(DReplyTo.self, forKey: .replyTo)
        copy = try? c.decode([DCopyPiece].self, forKey: .copy)
        voice = try? c.decode(DVoiceMark.self, forKey: .voice)
        restore = try? c.decode(DRestore.self, forKey: .restore)
        h = c.str(.h)
        queued = c.bool(.queued)
        files = ((try? c.decode([DFileLink].self, forKey: .files)) ?? []).filter { !$0.path.isEmpty }
        refs = ((try? c.decode([DWordRef].self, forKey: .refs)) ?? []).filter { !$0.word.isEmpty }
        links = ((try? c.decode([DNamedLink].self, forKey: .links)) ?? []).filter { !$0.ref.isEmpty && !$0.text.isEmpty }
        imageEntry = c.str(.imageEntry)
        // a hub before 0.18 sends its own message that carries a turn on after a restart as the person's; a newer one sends this note
        if kind == "user", text.hasPrefix("Backplane restarted while you were working. Continue where you left off.") {
            kind = "note"; label = "restart"; tone = "info restart"; text = "Interrupted by a restart, picking up again"
            restore = nil
        }
    }
    /// The message's reference words of every kind by the word as written (docs/PHONE-DATA.md, Pills).
    var pills: [String: DWordRef] { refs.isEmpty ? [:] : Dictionary(refs.map { ($0.word, $0) }, uniquingKeysWith: { a, _ in a }) }
}

/// A thread kicked off by `thread_launch` during a turn (data/1 `launched`), shown as a compact clickable pill.
struct DLaunchedThread: Codable, Equatable, Hashable, Identifiable {
    var threadId: String
    var title: String = ""
    var projectId: String = ""
    var projectName: String = ""
    var machine: String = ""
    var label: String = ""
    var url: String = ""
    var replyTo: String = ""
    var at: Int = 0
    var id: String { threadId }
    enum CodingKeys: String, CodingKey { case threadId, title, projectId, projectName, machine, label, url, replyTo, at }
    init(threadId: String, title: String = "", projectId: String = "", projectName: String = "", machine: String = "", label: String = "", url: String = "", replyTo: String = "", at: Int = 0) {
        self.threadId = threadId; self.title = title; self.projectId = projectId; self.projectName = projectName
        self.machine = machine; self.label = label; self.url = url; self.replyTo = replyTo; self.at = at
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        threadId = c.str(.threadId); title = c.str(.title); projectId = c.str(.projectId); projectName = c.str(.projectName)
        machine = c.str(.machine); label = c.str(.label); url = c.str(.url); replyTo = c.str(.replyTo); at = c.int(.at)
    }
    var displayLabel: String {
        let trimmed = label.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return trimmed }
        let p = projectName.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "%"))
        let t = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let tid = threadId.trimmingCharacters(in: .whitespacesAndNewlines)
        let base: String = (!p.isEmpty && !t.isEmpty) ? "%\(p) · \(t)" : (!t.isEmpty ? t : (!p.isEmpty ? "%\(p) · \(tid)" : tid))
        let m = machine.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "~"))
        return m.isEmpty ? base : "\(base) · ~\(m)"
    }
    var openUrl: String {
        let u = url.trimmingCharacters(in: .whitespacesAndNewlines)
        return u.isEmpty ? "backplane://thread/\(threadId.trimmingCharacters(in: .whitespacesAndNewlines))" : u
    }
    static func dedupe(_ items: [DLaunchedThread]) -> [DLaunchedThread] {
        var seen: Set<String> = []
        var out: [DLaunchedThread] = []
        for item in items {
            let tid = item.threadId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !tid.isEmpty, seen.insert(tid).inserted else { continue }
            var clean = item
            clean.threadId = tid
            out.append(clean)
        }
        return out
    }
}

/// A resolved word of a message or a draft (data/1 `refs`, `mentions.resolve`; docs/PHONE-DATA.md, Pills): `word` is the word as written with its
/// sigil, `kind` what it points at (`bot`, `thread`, `project`, `room`, `machine`, `model`, `skill`), `label` its name, `id` what the app opens (a
/// thread's, a project's, a bot's, a room's; none for a model or a machine) and `desc` a line about it. A skill's adds `name` (its full name), `state`
/// (how the thread's agent has it: `ok` loads it itself, `file` reads its SKILL.md, `missing` no such skill), `note` and `path`.
struct DWordRef: Codable, Equatable {
    var word: String; var kind: String; var id: String = ""; var label: String = ""; var name: String = ""; var note: String = ""; var state: String = ""; var desc: String = ""; var path: String = ""
    enum CodingKeys: String, CodingKey { case word, kind, id, label, name, note, state, desc, path }
    init(word: String, kind: String, id: String = "", label: String = "", name: String = "", state: String = "", desc: String = "") {
        self.word = word; self.kind = kind; self.id = id; self.label = label; self.name = name; self.state = state; self.desc = desc
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        word = c.str(.word); kind = c.str(.kind); id = c.str(.id); label = c.str(.label); name = c.str(.name); note = c.str(.note); state = c.str(.state); desc = c.str(.desc); path = c.str(.path)
    }
    var isSkill: Bool { kind == "skill" }
    /// A word that names no skill: the one pill drawn dim and dashed.
    var missing: Bool { isSkill && state == "missing" }
    /// The word's sigil, as written.
    var sigil: String { String(word.prefix(1)) }
    /// The name a pill's card and VoiceOver say: a skill's full name, else the label, else the word without its sigil.
    var shown: String { !name.isEmpty ? name : !label.isEmpty ? label : String(word.dropFirst()) }
    /// Whether its card offers Open: a thread, a project, a bot or a room the hub gave an id for.
    var opens: Bool { !id.isEmpty && ["thread", "project", "bot", "room"].contains(kind) }
    /// The kind a sigil's word names (a pick from the mention bar, before the hub has answered); "" for no sigil of ours.
    static func kind(sigil: String) -> String {
        switch sigil { case "@": "bot"; case ">": "thread"; case "%": "project"; case "#": "room"; case "&": "model"; case "~": "machine"; case "$": "skill"; default: "" }
    }
}
struct DWordRefs: Decodable { var refs: [DWordRef]
    enum CodingKeys: String, CodingKey { case refs }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); refs = ((try? c.decode([DWordRef].self, forKey: .refs)) ?? []).filter { !$0.word.isEmpty } } }

/// Mailroom push notification card (data/1 `push`): one update, or a burst of them in one card. The hub says every word: `title`, `body` and
/// `next` are plain (a folded row, a read card's line); `titleMd`, `previewMd`, `bodyMd` and `nextMd` are the same as Markdown with every mark
/// closed (`previewMd` only when the body folds); `links` are the card's buttons.
struct DPushLink: Codable, Equatable, Hashable {
    var label = ""; var url = ""
    enum CodingKeys: String, CodingKey { case label, url }
    init(label: String, url: String) { self.label = label; self.url = url }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); label = c.str(.label); url = c.str(.url) }
}
struct DPushItem: Codable, Equatable {
    var kind = "notice"; var badge = "UPDATE"; var tone = "dim"; var title = ""; var body = ""
    var source = ""; var ref = ""; var refLabel = ""; var refUrl = ""; var checks = ""; var next = ""; var at = 0
    var titleMd = ""; var bodyMd = ""; var previewMd = ""; var nextMd = ""; var links: [DPushLink] = []
    var project: DProject?
    enum CodingKeys: String, CodingKey { case kind, badge, tone, title, body, source, project, ref, refLabel, refUrl, checks, next, at, titleMd, bodyMd, previewMd, nextMd, links }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        kind = c.str(.kind); badge = c.str(.badge); tone = c.str(.tone); title = c.str(.title); body = c.str(.body)
        project = try? c.decode(DProject.self, forKey: .project)
        source = c.str(.source); ref = c.str(.ref); refLabel = c.str(.refLabel); refUrl = c.str(.refUrl)
        checks = c.str(.checks); next = c.str(.next); at = c.int(.at)
        titleMd = c.str(.titleMd); bodyMd = c.str(.bodyMd); previewMd = c.str(.previewMd); nextMd = c.str(.nextMd)
        links = ((try? c.decode([DPushLink].self, forKey: .links)) ?? []).filter { !$0.label.isEmpty && !$0.url.isEmpty }
    }
    /// The buttons as the hub lists them; an older hub's one (`refLabel`, `refUrl`).
    var shownLinks: [DPushLink] { !links.isEmpty ? links : (refLabel.isEmpty || refUrl.isEmpty ? [] : [DPushLink(label: refLabel, url: refUrl)]) }
    /// A field's Markdown, or its plain words from a hub that sends none.
    var titleText: String { titleMd.isEmpty ? title : titleMd }
    var bodyText: String { bodyMd.isEmpty ? body : bodyMd }
    var nextText: String { nextMd.isEmpty ? next : nextMd }
}
struct DPush: Codable, Equatable {
    var urgent = false; var acked = false; var summary = ""; var items: [DPushItem] = []
    enum CodingKeys: String, CodingKey { case urgent, acked, summary, items }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        urgent = c.bool(.urgent); acked = c.bool(.acked); summary = c.str(.summary)
        items = (try? c.decode([DPushItem].self, forKey: .items)) ?? []
    }
}

/// A spoken message's mark (docs/PHONE-DATA.md, Entry `voice`): the engine, its mean confidence (0…1), the words it was unsure of, typed in after.
struct DVoiceMark: Codable, Equatable {
    var stt = ""; var conf: Double?; var doubt: [String] = []; var edited = false
    enum CodingKeys: String, CodingKey { case stt, conf, doubt, edited }
    init(stt: String = "", conf: Double? = nil, doubt: [String] = [], edited: Bool = false) { self.stt = stt; self.conf = conf; self.doubt = doubt; self.edited = edited }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); stt = c.str(.stt); conf = try? c.decode(Double.self, forKey: .conf); doubt = (try? c.decode([String].self, forKey: .doubt)) ?? []; edited = c.bool(.edited) }
    init(_ o: [String: Any]) { stt = o["stt"] as? String ?? ""; conf = (o["conf"] as? Double) ?? (o["conf"] as? Int).map(Double.init); doubt = o["doubt"] as? [String] ?? []; edited = o["edited"] as? Bool ?? false }
}

/// What a reply answers (docs/PHONE-DATA.md, Entry): the message's id and its first line.
/// Restore to before this (data/1 `restore` on a user entry): the turn (0 for a snapshot from before it was named), its short commit, and the short info
/// its confirm shows. `thread.restore {thread, turn, commit}` does it.
struct DRestore: Codable, Equatable, Identifiable {
    var turn: Int; var commit: String; var info: String
    var id: String { "\(turn):\(commit)" }
    enum CodingKeys: String, CodingKey { case turn, commit, info }
    init(turn: Int, commit: String, info: String) { self.turn = turn; self.commit = commit; self.info = info }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); turn = c.int(.turn); commit = c.str(.commit); info = c.str(.info) }
}

struct DReplyTo: Codable, Equatable {
    var id: String; var quote: String
    enum CodingKeys: String, CodingKey { case id, quote }
    init(id: String, quote: String) { self.id = id; self.quote = quote }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); id = c.str(.id); quote = c.str(.quote) }
}

/// A `/give` received (docs/PHONE-DATA.md, Handoffs): where it came from, the person's note, the summary and what the work touched; a reference opens by `link.resolve {url, thread}`.
struct DHandoff: Codable, Equatable {
    var from: String; var title: String; var note: String; var summary: String; var refs: [DHandoffRef]
    var fromMachine: String = ""; var gitBranch: String = ""; var gitStatus: String = ""; var patchPath: String = ""
    enum CodingKeys: String, CodingKey { case from, title, note, summary, refs, fromMachine = "from_machine", gitBranch = "git_branch", gitStatus = "git_status", patchPath = "patch_path" }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        from = c.str(.from); title = c.str(.title); note = c.str(.note); summary = c.str(.summary); refs = (try? c.decode([DHandoffRef].self, forKey: .refs)) ?? []
        fromMachine = c.str(.fromMachine); gitBranch = c.str(.gitBranch); gitStatus = c.str(.gitStatus); patchPath = c.str(.patchPath)
    }
}
struct DHandoffRef: Codable, Equatable {
    var kind: String; var label: String; var url: String; var thread: String
    enum CodingKeys: String, CodingKey { case kind, label, url, thread }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); kind = c.str(.kind); label = c.str(.label); url = c.str(.url); thread = c.str(.thread) }
}

/// Sidebar names can match a catalog message. Identify controls by the hub's fields, before translating.
enum SidebarText {
    static func section(_ title: String, id: String) -> String {
        id.hasPrefix("group:") ? title : Tr.t(title)
    }

    /// The hub sends both real groups and No group as "group". Only the latter has an empty destination.
    static func groupTarget(_ label: String, id: String, value: String) -> String {
        guard id == "group", let sep = value.firstIndex(of: "\u{1f}"), value.index(after: sep) != value.endIndex else { return Tr.t(label) }
        return label
    }

    /// present/screen.rs sends complete phrases. Pass the name as a literal argument so Tr.t can't translate it too.
    static func machineLine(_ text: String, local: Bool = false) -> String {
        func after(_ prefix: String) -> String? { text.hasPrefix(prefix) ? String(text.dropFirst(prefix.count)) : nil }
        func name(_ s: String) -> String { local && s == "this machine" ? Tr.t(s) : s }
        if let m = after("runs on ") { return Tr.ios_machine_runs(machine: name(m)) }
        if let m = after("also on ") { return Tr.ios_machine_also(machines: m) }
        if let m = after("on ") { return Tr.ios_machine_on(machine: m) }
        if let m = after("Wait for ") { return Tr.teach_step_wait(target: m) }
        if let m = after("New thread on ") { return Tr.ios_newon(machine: name(m)) }
        return Tr.t(text)
    }
}

/// Where a project or thread of another machine runs (docs/PHONE-DATA.md, Your machines): `short` on a row, `name` in the header, `label` "on desktop" after a project's name,
/// `runs` "runs on desktop" over the composer; `away` draws it dimmer.
struct DMark: Codable, Equatable, Hashable {
    var name: String; var short: String; var away: Bool; var label: String; var runs: String
    enum CodingKeys: String, CodingKey { case name, short, away, label, runs }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); name = c.str(.name); short = c.str(.short); away = c.bool(.away); label = c.str(.label); runs = c.str(.runs) }
}
/// Where a new thread may start: `value` is the project's id there (this machine's, or `<link>~<id>`).
struct DNewOn: Codable, Equatable, Hashable {
    var value: String; var label: String; var away: Bool
    // Older hubs include the away marker in the label. An online name may itself end in " (away)".
    private var markedAway: Bool { away && label.hasPrefix("New thread on ") && label.hasSuffix(" (away)") }
    var line: String {
        if markedAway { return Tr.ios_newon_away(machine: String(label.dropFirst("New thread on ".count).dropLast(" (away)".count))) }
        return SidebarText.machineLine(label, local: !value.contains("~"))
    }
    var displayLabel: String { away && !markedAway ? Tr.ios_machine_away(label: line) : line }
    enum CodingKeys: String, CodingKey { case value, label, away }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); value = c.str(.value); label = c.str(.label); away = c.bool(.away) }
}
/// A row of the machine switcher (the title's menu): "" every machine, "@here" this one, else a linked machine's name.
struct DChip: Codable, Equatable, Identifiable {
    var value: String; var label: String; var on: Bool; var away: Bool; var hint: String
    var id: String { value }
    var displayLabel: String { value.isEmpty ? Tr.t("All machines") : value == "@here" && label == "This machine" ? Tr.t(label) : label }
    var displayHint: String {
        if hint.isEmpty { return displayLabel }
        if value.isEmpty || (value == "@here" && hint == "This machine") { return Tr.t(hint) }
        return away && hint == value + " · away" ? Tr.ios_machine_away(label: value) : hint
    }
    enum CodingKeys: String, CodingKey { case value, label, on, away, hint }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); value = c.str(.value); label = c.str(.label); on = c.bool(.on); away = c.bool(.away); hint = c.str(.hint) }
}

struct DProject: Codable, Equatable, Identifiable {
    var id: String
    var title: String
    var root: String
    var threadCount: Int
    var settledCount: Int?   // the hub's count of its settled threads (feature `settled`); nil from a hub before it
    var updatedAt: Int
    var waiting: Int
    var icon: String   // the badge the hub names: an icon and its colour as "#rrggbb"
    var css: String
    var mark: DMark?         // another machine's project: where it is
    var also: String         // this machine's project that is also on a linked machine: "also on desktop"
    var newOn: [DNewOn]      // where a new thread can start, when more than one machine has this project
    var runsOn: String       // "runs on desktop": where a new thread starts (the first of newOn); "" from an older hub
    var key: String          // the project's key over machines (its remote): a section row names its project by it
    var gone = false         // its folder is not there any more (data/1 `gone`): the project page says so
    enum CodingKeys: String, CodingKey { case id, title, root, threadCount, settledCount, updatedAt, waiting, icon, css, mark, also, newOn, runsOn, key, gone }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.str(.id); title = c.str(.title); root = c.str(.root); threadCount = c.int(.threadCount); settledCount = try? c.decode(Int.self, forKey: .settledCount); updatedAt = c.int(.updatedAt); waiting = c.int(.waiting)
        icon = c.str(.icon); css = c.str(.css)
        mark = try? c.decode(DMark.self, forKey: .mark); also = c.str(.also); newOn = (try? c.decode([DNewOn].self, forKey: .newOn)) ?? []; runsOn = c.str(.runsOn); key = c.str(.key)
        gone = (try? c.decode(Bool.self, forKey: .gone)) ?? false
    }
}

struct DThread: Codable, Equatable, Identifiable, NestedThread {
    static func chipResetTime(at: Int, now: Int) -> String? {
        guard at > now else { return nil }
        let minutes = (at - now - 1) / 60 + 1
        if minutes >= 1440 { return Tr.gpui_acct_in_days(d: String(minutes / 1440), h: String(minutes / 60 % 24)) }
        if minutes >= 60 { return Tr.gpui_acct_in_hours(h: String(minutes / 60), m: String(minutes % 60)) }
        return Tr.gpui_acct_in_minutes(m: String(minutes))
    }

    /// Translate the hub's model chip settings while retaining provider and model names.
    static func modelChip(_ chip: String) -> String {
        let fields = chip.components(separatedBy: " / ")
        guard fields.count == 3 else { return chip }
        let model = fields[1] == "default" ? Tr.k("ios.model.default") : fields[1]
        let level = fields[2] == "auto" ? Tr.k("model.level.auto") : fields[2]
        return [fields[0], model, level].joined(separator: " / ")
    }

    var id: String
    var project: String
    var title: String
    var state: String   // idle | working | asking | failed
    var updatedAt: Int
    var pinned: Bool
    var pinOrder: Int
    var settled: Bool
    var settledAt: Int   // when it was settled, unix ms; 0 when it is not
    var archived: Bool
    var provider: String
    var model: String
    var effort: String
    var runtime: String
    var chipResetAt: Int?    // epoch seconds for the percentage in chip
    var chip: String    // the composer's "claude / opus / high", in the hub's words
    var preview: String
    var waiting: Int
    var parent: String   // the thread it is a subthread of; "" at the top level
    var history: Bool    // an old Scratch chat (feature history): listed under Conversation history, never under a project
    var status: String   // the sidebar dot's word (feature status): finished is the desktop's green dot (a turn done, not yet settled); "" from an older hub
    var mark: DMark?     // the machine it runs on when it is another one; nil for this hub's own
    var swarm: String    // the swarm (its room) this thread is a member of, "" for none (feature swarm): left out of its project's list
    var memory: DMemory? // infinite context: how far its memory is written (the hub's bots/recall/progress.rs); nil for a thread without it
    var planMode: DPlanMode? = nil
    var forkOf = ""      // a fork: the thread it forked from (data/1 `forkOf`); its actions offer Back to the original
    var bot = ""         // the bot whose own thread it is (docs/BOT-THREADS.md); "" for a project's, a chat or a bot's chat
    var ctxPct: Int? = nil   // how full its context is, 0...100 (data/1 `ctxPct`, the desktop composer's "ctx N%"); nil while not known
    var suggest = ""     // the next prompt its agent predicted (data/1 `suggest`), for the empty message box; "" for none
    enum CodingKeys: String, CodingKey { case id, project, title, state, updatedAt, pinned, pinOrder, settled, settledAt, archived, provider, model, effort, runtime, chip, chipResetAt, preview, waiting, parent, history, status, mark, swarm, memory, planMode, forkOf, bot, ctxPct, suggest }
    init(id: String, project: String = "", title: String = "", state: String = "idle", updatedAt: Int = 0, pinned: Bool = false, pinOrder: Int = 0, settled: Bool = false, settledAt: Int = 0, archived: Bool = false, provider: String = "", model: String = "", effort: String = "", runtime: String = "", chip: String = "", preview: String = "", waiting: Int = 0, parent: String = "", history: Bool = false, status: String = "", mark: DMark? = nil, swarm: String = "", memory: DMemory? = nil, planMode: DPlanMode? = nil) {
        self.id = id; self.project = project; self.title = title; self.state = state; self.updatedAt = updatedAt
        self.pinned = pinned; self.pinOrder = pinOrder; self.settled = settled; self.settledAt = settledAt; self.archived = archived
        self.provider = provider; self.model = model; self.effort = effort; self.runtime = runtime; self.chip = chip
        self.preview = preview; self.waiting = waiting; self.parent = parent; self.history = history; self.status = status
        self.mark = mark; self.swarm = swarm; self.memory = memory; self.planMode = planMode
    }
    static func stub(id: String, project: String = "", title: String) -> DThread { DThread(id: id, project: project, title: title) }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.str(.id); project = c.str(.project); title = c.str(.title); state = c.str(.state); updatedAt = c.int(.updatedAt)
        pinned = c.bool(.pinned); pinOrder = c.int(.pinOrder); settled = c.bool(.settled); settledAt = c.int(.settledAt); archived = c.bool(.archived)
        provider = c.str(.provider); model = c.str(.model); effort = c.str(.effort); runtime = c.str(.runtime); chip = c.str(.chip); preview = c.str(.preview); waiting = c.int(.waiting); parent = c.str(.parent); history = c.bool(.history); status = c.str(.status); mark = try? c.decode(DMark.self, forKey: .mark); swarm = c.str(.swarm)
        memory = try? c.decode(DMemory.self, forKey: .memory)
        planMode = try? c.decode(DPlanMode.self, forKey: .planMode)
        forkOf = c.str(.forkOf); bot = c.str(.bot)
        chipResetAt = try? c.decode(Int.self, forKey: .chipResetAt)
        ctxPct = try? c.decode(Int.self, forKey: .ctxPct)
        suggest = c.str(.suggest)
    }
}
/// The predicted prompts this phone no longer offers: `by` thread those put away with × or by a message sent (while the hub still says those very words), and
/// the threads a message was `sent` to from here, and when: what the hub says until its turn runs, or for `sentFor` (it may run unseen), is put away too.
struct SuggestAway: Equatable {
    private var by: [String: String] = [:]
    private var waits: [String: Date] = [:]
    static let sentFor: TimeInterval = 10
    /// What the strip over the box shows of what the hub says; "" for nothing, while there is a draft or a turn runs.
    func offer(_ thread: String, _ hub: String, draft: String, running: Bool = false) -> String {
        draft.isEmpty && !running && by[thread] != hub && waits[thread] == nil ? hub : ""
    }
    mutating func put(_ thread: String, _ hub: String) { by[thread] = hub }
    /// `hub`: what it says there now.
    mutating func sent(_ thread: String, _ hub: String, now: Date = Date()) { if !hub.isEmpty { by[thread] = hub }; waits[thread] = now }
    /// The hub's word now: another prediction (or none) ends the one put away, a running turn or time the wait after a send.
    mutating func heard(_ thread: String, _ hub: String, running: Bool, now: Date = Date()) {
        if let at = waits[thread], running || now.timeIntervalSince(at) > Self.sentFor { waits[thread] = nil }
        if waits[thread] != nil && !hub.isEmpty { by[thread] = hub }
        if let was = by[thread], was != hub { by[thread] = nil }
    }
}
/// A thread's memory progress, every word the hub's: the bar is `done` of `total`, `state` caught | behind | held.
struct DMemory: Codable, Equatable, Hashable {
    var done: Int; var total: Int; var state: String; var line: String; var status: String; var lines: String; var viewLine: String
    enum CodingKeys: String, CodingKey { case done, total, state, line, status, lines, viewLine }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); done = c.int(.done); total = c.int(.total); state = c.str(.state); line = c.str(.line); status = c.str(.status); lines = c.str(.lines); viewLine = c.str(.viewLine) }
    var fill: Double { total > 0 ? min(1, Double(done) / Double(total)) : 1 }
}

// replies
struct DProjectsPage: Decodable { var projects: [DProject]; var next: String?; var machines: [DChip]?
    enum CodingKeys: String, CodingKey { case projects, next, machines }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); projects = (try? c.decode([DProject].self, forKey: .projects)) ?? []; next = try? c.decode(String.self, forKey: .next); machines = try? c.decode([DChip].self, forKey: .machines) } }
struct DThreadsPage: Decodable { var threads: [DThread]; var next: String?; var machines: [DChip]?
    enum CodingKeys: String, CodingKey { case threads, next, machines }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); threads = (try? c.decode([DThread].self, forKey: .threads)) ?? []; next = try? c.decode(String.self, forKey: .next); machines = try? c.decode([DChip].self, forKey: .machines) } }
struct DEntriesPage: Decodable { var thread: DThread?; var entries: [DEntry]; var next: String?
    enum CodingKeys: String, CodingKey { case thread, entries, next }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); thread = try? c.decode(DThread.self, forKey: .thread); entries = (try? c.decode([DEntry].self, forKey: .entries)) ?? []; next = try? c.decode(String.self, forKey: .next) } }
struct DProjectReply: Decodable { var project: DProject }
struct DThreadReply: Decodable { var thread: DThread; var text: String? }
struct DEntryReply: Decodable { var entry: DEntry }
struct DDirs: Decodable { var path: String; var parent: String; var dirs: [String]
    enum CodingKeys: String, CodingKey { case path, parent, dirs }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); path = c.str(.path); parent = c.str(.parent); dirs = (try? c.decode([String].self, forKey: .dirs)) ?? [] } }
struct DSubReply: Decodable { var sub: Int
    enum CodingKeys: String, CodingKey { case sub }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); sub = c.int(.sub) } }
/// `badge.list`: the tints and icons a project may take.
struct DBadgeList: Decodable {
    struct Tint: Decodable { var name: String; var css: String }
    var colors: [Tint]; var icons: [String]
}
struct DEmpty: Decodable { init(from d: Decoder) throws {} }
/// One project an improvement may go to (`improvements.projects`): `short` names the linked machine it is on, "" for the hub's own.
struct DImpProject: Decodable, Identifiable { var id: String; var title: String; var root: String; var machine: String; var short: String }
struct DImpProjects: Decodable { var project: String; var projects: [DImpProject] }
struct DAttachmentData: Decodable { var mime: String; var data: String; var blob: String
    enum CodingKeys: String, CodingKey { case mime, data, blob }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); mime = c.str(.mime); data = c.str(.data); blob = c.str(.blob) } }

/// `thread.queue` → `{rows, more}`; `queue.act` → `{}`, or `{text}` from q-edit / o-edit (rows: Outbox.swift `DQueueRow`)
struct DQueueReply: Decodable {
    var rows: [DQueueRow]
    var more: String
    enum CodingKeys: String, CodingKey { case rows, more }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); rows = (try? c.decode([DQueueRow].self, forKey: .rows)) ?? []; more = c.str(.more) }
}
struct DQueueActReply: Decodable { var text: String? }

struct DError: Error, LocalizedError {
    var code: String
    var message: String
    var errorDescription: String? { message.isEmpty ? code : message }
}

// MARK: data/1 additions (hello.features: actions, search, models, mentions, bots, notify; native/host/src/data/ext.rs)
/// `bots.list` row's `ask`: Delete bot's confirm (bots/api.rs `delete_ask`), shown as it is, translated.
struct DBotAsk: Codable, Equatable {
    var title: String = ""; var body: String = ""; var yes: String = ""
    enum CodingKeys: String, CodingKey { case title, body, yes }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); title = c.str(.title); body = c.str(.body); yes = c.str(.yes) }
    /// The confirm for `bot`: the hub's words, or (an older hub) its name alone and the plain Delete bot.
    static func of(_ bot: DBot) -> (title: String, body: String, yes: String) {
        let a = bot.ask
        return (a.map { $0.title.isEmpty ? nil : Tr.t($0.title) }.flatMap { $0 } ?? Tr.native_bot_delete_ask(name: bot.name),
                a.map { $0.body.isEmpty ? "" : Tr.t($0.body) } ?? "", a.map { $0.yes.isEmpty ? nil : Tr.t($0.yes) }.flatMap { $0 } ?? Tr.t("Delete bot"))
    }
}
/// The threads a bot owns, as the hub lists them under it (`bots.list` `work`, docs/BOT-THREADS.md): `few` show, `more` on a press; `key` is what its fold is kept by.
struct DBotWork: Codable, Equatable {
    var rows: [DSecRow]; var few: Int; var more: Int; var key: String; var folded: Bool; var running: Int; var needs: Int; var failed: Int
    enum CodingKeys: String, CodingKey { case rows, few, more, key, folded, running, needs, failed }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); rows = (try? c.decode([DSecRow].self, forKey: .rows)) ?? []; few = c.int(.few); more = c.int(.more); key = c.str(.key); folded = c.bool(.folded); running = c.int(.running); needs = c.int(.needs); failed = c.int(.failed) }
    /// The rows to draw; `all`: "n more" was pressed.
    func shown(all: Bool) -> [DSecRow] { all ? rows : Array(rows.prefix(few)) }
}
struct DBot: Codable, Equatable, Identifiable {
    var id: String; var name: String; var thread: String; var uber: Bool
    var mark: DMark?     // a bot of a linked machine: where it is; nil for this hub's own
    var note: String = "" // the uberbot during a home move: "Moving to boat-hub", or that it did not move
    var delete: Bool = false // the hub offers Delete bot for it (a bot of this hub that is not the uberbot)
    var look: Int = 0     // its cat (feature cats): the look, 0..72
    var color: String = "" // and its fur, "#rrggbb" or "" for the coat's own
    var work: DBotWork? // the threads it owns; nil when it has none (or an older hub)
    var ask: DBotAsk? // Delete bot's confirm as the hub words it (the bot by name, what goes with it); nil from an older hub
    var mode: String = "" // who does its long work: "coordinator" hands it to threads of its own; "" for a linked machine's bot or an older hub
    enum CodingKeys: String, CodingKey { case id, name, thread, uber, mark, note, delete, look, color, ask, work, mode }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); id = c.str(.id); name = c.str(.name); thread = c.str(.thread); uber = c.bool(.uber); mark = try? c.decode(DMark.self, forKey: .mark); note = c.str(.note); delete = c.bool(.delete); look = c.int(.look); color = c.str(.color); ask = try? c.decode(DBotAsk.self, forKey: .ask); work = try? c.decode(DBotWork.self, forKey: .work); mode = c.str(.mode) }
    /// The open chat `open` after a home move: the same bot's thread on its new home (`<link>~<id>` there, or the plain id back here); nil when it did not move.
    /// `known`: the bot that chat was last seen to be (a move lists it gone for a moment between the old home letting go and the new one showing it).
    static func followed(_ open: String, _ known: DBot?, _ now: [DBot]) -> String? {
        let local = { (s: String) in String(s.split(separator: "~").last ?? Substring(s)) }
        guard let b = known, b.thread == open, !now.contains(where: { $0.thread == open }) else { return nil }
        return now.first(where: { local($0.id) == local(b.id) && local($0.thread) == local(open) })?.thread
    }
}
struct DRoom: Codable, Equatable, Hashable, Identifiable {
    var id: String; var name: String
    var mark: DMark?     // a room of a linked machine: where it is
    var delete: Bool = false // the hub offers Delete room for it (a room of this hub)
    var project: String = "" // the one project it belongs to, whose row lists it; "" for a room of no one project (an older hub sends none)
    enum CodingKeys: String, CodingKey { case id, name, mark, delete, project }
    // (a sections row's id is "<hub>|<room>": the room's own id is what its page opens with)
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); id = c.str(.id).split(separator: "|").last.map(String.init) ?? ""; name = c.str(.name); mark = try? c.decode(DMark.self, forKey: .mark); delete = c.bool(.delete); project = c.str(.project) }
    /// The Crew list's rooms: those of no one project. A project's are under its row (`DSecRow.shownRooms`).
    static func crew(_ rooms: [DRoom]) -> [DRoom] { rooms.filter(\.project.isEmpty) }
}
struct DDirectory: Decodable { var bots: [DBot]; var rooms: [DRoom]
    enum CodingKeys: String, CodingKey { case bots, rooms }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); bots = (try? c.decode([DBot].self, forKey: .bots)) ?? []; rooms = (try? c.decode([DRoom].self, forKey: .rooms)) ?? [] } }
struct DPost: Decodable, Identifiable {
    var id: String; var from: String; var text: String; var at: Int
    var copy: [DCopyPiece]?   // its code to copy, as the hub lists it; nil: the phone's own rules (Copyable.spans)
    var images: [String]
    var links: [DNamedLink]   // what the hub calls the Backplane references of the text (RefLinks.swift)
    enum CodingKeys: String, CodingKey { case id, from, text, at, copy, images, links }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); id = c.str(.id); from = c.str(.from); text = c.str(.text); at = c.int(.at); images = (try? c.decode([String].self, forKey: .images)) ?? []; links = (try? c.decode([DNamedLink].self, forKey: .links)) ?? []; copy = try? c.decode([DCopyPiece].self, forKey: .copy) }
}
struct DPosts: Decodable { let posts: [DPost] }
struct DThreadOpt: Decodable { var thread: DThread?
    enum CodingKeys: String, CodingKey { case thread }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); thread = try? c.decode(DThread.self, forKey: .thread) } }
/// `history.list`: Conversation history, the old Scratch chats (`live` always shown, `threads` the rest a page at a time, `count` every chat).
struct DHistory: Decodable { var live: [DThread] = []; var threads: [DThread] = []; var next: String?; var count = 0
    enum CodingKeys: String, CodingKey { case live, threads, next, count }
    init() {}
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); live = (try? c.decode([DThread].self, forKey: .live)) ?? []; threads = (try? c.decode([DThread].self, forKey: .threads)) ?? []; next = try? c.decode(String.self, forKey: .next); count = (try? c.decode(Int.self, forKey: .count)) ?? 0 } }
struct DSearch: Decodable { var threads: [DThread]; var projects: [DProject]; var messages: [DHit]
    enum CodingKeys: String, CodingKey { case threads, projects, messages }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); threads = (try? c.decode([DThread].self, forKey: .threads)) ?? []; projects = (try? c.decode([DProject].self, forKey: .projects)) ?? []; messages = (try? c.decode([DHit].self, forKey: .messages)) ?? [] } }
// the picker under the composer (`thread.picker`): sections the hub lists, drawn in order; a press is `thread.pick`
struct DChoice: Decodable, Identifiable {
    var label: String; var value: String; var on: Bool; var ok: Bool; var why: String; var id: String { value }
    var cost: String // a speed detent's cost against Normal ("×2 cost"), "" when none is known
    var note: String // CLI description (e.g. Codex effort note), "" when none
    enum CodingKeys: String, CodingKey { case label, value, on, ok, why, cost, note }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); value = c.str(.value); label = c.str(.label).isEmpty ? c.str(.value) : c.str(.label); on = c.bool(.on); ok = (try? c.decode(Bool.self, forKey: .ok)) ?? true; why = c.str(.why); cost = c.str(.cost); note = c.str(.note) }
}
struct DPickerSection: Decodable, Identifiable {
    var title: String; var action: String; var choices: [DChoice]; var id: String { action }
    var dial: Bool // the speed dial (issue #1166): its choices are detents, drawn as a knob
    enum CodingKeys: String, CodingKey { case title, action, choices, dial }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); title = c.str(.title); action = c.str(.action); choices = (try? c.decode([DChoice].self, forKey: .choices)) ?? []; dial = c.bool(.dial) }
}
struct DPicker: Decodable { var chip: String; var sections: [DPickerSection]
    /// The approval level in force, in the hub's words ("Full access"); "" when the hub lists none.
    var approval: String { sections.first { $0.action == "runtime" }?.choices.first { $0.on }?.label ?? "" }
    var favorites: [DFavorite]? // the starred models (`models.favorites`, the same on every machine and client); nil from a hub that keeps none
    enum CodingKeys: String, CodingKey { case chip, sections, favorites }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); chip = c.str(.chip); sections = (try? c.decode([DPickerSection].self, forKey: .sections)) ?? []; favorites = try? c.decode([DFavorite].self, forKey: .favorites) } }
struct DPickerReply: Decodable { var picker: DPicker }
/// Buy it (feature buy, `thread.buy`): the desktop header's button for a thread, in the hub's words; `order.buy` answers the buy thread made.
struct DBuy: Decodable, Equatable { var label = ""; var tip = ""
    var thread = "" // a project page's Buy it: the thread the hub buys from (`thread.buy {project}`)
    var leadDays = 0; var estimateWarnings = ""
    enum K: String, CodingKey { case label, tip, thread, lead_days, estimate_warnings }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); label = c.str(.label); tip = c.str(.tip); thread = c.str(.thread); leadDays = max(0, c.int(.lead_days)); estimateWarnings = c.str(.estimate_warnings) } }
/// The top of a project's page (feature projectcard, `project.card`): its goal and its boards by name.
struct DProjectCard: Decodable, Equatable { var goal = ""; var boards: [String] = []; var leadDays = 0; var estimateWarnings = ""
    enum K: String, CodingKey { case goal, boards, lead_days, estimate_warnings }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); goal = c.str(.goal); boards = ((try? c.decode([String].self, forKey: .boards)) ?? []).filter { !$0.isEmpty }; leadDays = max(0, c.int(.lead_days)); estimateWarnings = c.str(.estimate_warnings) } }
struct DBuyReply: Decodable { var buy: DBuy?
    enum K: String, CodingKey { case buy }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); buy = try? c.decode(DBuy.self, forKey: .buy) } }
struct DThreadRef: Decodable { var thread: String
    enum K: String, CodingKey { case thread }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); thread = c.str(.thread) } }
/// What was said (`search`'s `messages`, `find`'s `matches`): `msg` is the entry it is in, `text` a line around the first word; `search` also names the
/// thread, its title and its project's. `at` in ms (an older hub said seconds).
struct DHit: Decodable, Identifiable { var thread = "", title = "", project = "", msg = "", role = "", text = ""; var at = 0; var id: String { thread + "|" + msg + "|\(at)" }
    enum K: String, CodingKey { case thread, title, project, msg, role, text, at }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); thread = c.str(.thread); title = c.str(.title); project = c.str(.project); msg = c.str(.msg); role = c.str(.role); text = c.str(.text); at = c.int(.at); if at > 0 && at < 100_000_000_000 { at *= 1000 } } }
/// `find {thread, q}` (feature find): every message of the thread with every word, oldest first; `total` of them, `more` past the hub's cap.
struct DFind: Decodable { var q = ""; var matches: [DHit] = []; var total = 0; var more = false
    enum K: String, CodingKey { case q, matches, total, more }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); q = c.str(.q); matches = (try? c.decode([DHit].self, forKey: .matches)) ?? []; total = c.int(.total); more = c.bool(.more) } }
struct DHits: Decodable { var messages: [DHit]
    enum K: String, CodingKey { case messages }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); messages = (try? c.decode([DHit].self, forKey: .messages)) ?? [] } }
/// A buy thread's Order card (feature order, `thread.order`): the hub's, drawn as it says.
struct DOrderStep: Decodable, Equatable { var label = ""; var mark = ""
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); label = (try? c.decode(String.self, forKey: .label)) ?? ""; mark = (try? c.decode(String.self, forKey: .mark)) ?? "" }
    enum K: String, CodingKey { case label, mark } }
/// A board's specs as the hub says them before Buy now: its name and label/value rows (English words drawn through Tr.t).
struct DOrderSpecRow: Decodable, Equatable { var label = ""; var value = ""
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); label = (try? c.decode(String.self, forKey: .label)) ?? ""; value = (try? c.decode(String.self, forKey: .value)) ?? "" }
    enum K: String, CodingKey { case label, value } }
struct DOrderSpec: Decodable, Equatable { var name = ""; var rows: [DOrderSpecRow] = []
    init(from d: Decoder) throws { let c = try d.container(keyedBy: K.self); name = (try? c.decode(String.self, forKey: .name)) ?? ""; rows = (try? c.decode([DOrderSpecRow].self, forKey: .rows)) ?? [] }
    enum K: String, CodingKey { case name, rows } }
struct DOrder: Decodable, Equatable {
    enum Action: Equatable { case requote(primary: Bool), pay(primary: Bool) }
    static let requoteUnavailableText = "Make a new quote: the parts could not be priced a moment ago (sourcing was unavailable); nothing needs to change on the board."
    static let requoteStaleText = "Export the latest design files and make a new quote: the design changed after the last quote."
    var name = "", line = "", total = "", customs = "", pay = "", label = "", estimateWarnings = "", requoteText = ""
    var waiting = false, requote = false, stale = false, cancellable = false, dismissable = false
    var leadDays = 0; var steps: [DOrderStep] = []; var specs: [DOrderSpec] = []
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: K.self); func s(_ k: K) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }
        func b(_ k: K) -> Bool { (try? c.decode(Bool.self, forKey: k)) ?? false }
        name = s(.name); line = s(.line); total = s(.total); customs = s(.customs); pay = s(.pay); label = s(.label)
        waiting = b(.waiting); requote = b(.requote); stale = b(.stale); cancellable = b(.cancellable); dismissable = b(.dismissable)
        requoteText = s(.requote_text)
        steps = (try? c.decode([DOrderStep].self, forKey: .steps)) ?? []
        leadDays = max(0, (try? c.decode(Int.self, forKey: .lead_days)) ?? 0)
        estimateWarnings = s(.estimate_warnings)
        specs = (try? c.decode([DOrderSpec].self, forKey: .specs)) ?? []
    }
    enum K: String, CodingKey { case name, line, total, customs, pay, label, waiting, steps, lead_days, estimate_warnings, specs, requote, stale, requote_text, cancellable, dismissable }
    /// Only an http(s) link opens.
    var payURL: URL? { (pay.hasPrefix("https://") || pay.hasPrefix("http://")) ? URL(string: pay) : nil }
    var canCancelOrDismiss: Bool { cancellable || dismissable }
    var cancelNeedsConfirm: Bool { cancellable }
    var requotePrompt: String { !requoteText.isEmpty ? requoteText : (stale ? Self.requoteStaleText : Self.requoteUnavailableText) }
    /// Ordered action buttons for the card: Re-quote comes first as primary ahead of Buy when stale.
    var actions: [Action] {
        var out: [Action] = []
        if requote { out.append(.requote(primary: true)) }
        if payURL != nil { out.append(.pay(primary: !requote)) }
        return out
    }
}
struct DOrderReply: Decodable { var order: DOrder? }
/// The review bar over the message box (feature reviewmode, `thread.review`, #1305): `on` the thread is read-only and `text` says why; the button sends `value`
/// (false: Allow edits, review mode off; true: Read-only again). The hub's words, drawn as they are; nothing to draw is no bar.
struct DReviewBar: Decodable, Equatable {
    var on = false, value = false; var text = "", button = "", tip = ""
    init(on: Bool, text: String, button: String, tip: String, value: Bool) { self.on = on; self.text = text; self.button = button; self.tip = tip; self.value = value }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: K.self); func s(_ k: K) -> String { (try? c.decode(String.self, forKey: k)) ?? "" }; func b(_ k: K) -> Bool { (try? c.decode(Bool.self, forKey: k)) ?? false }
        on = b(.on); value = b(.value); text = s(.text); button = s(.button); tip = s(.tip)
    }
    enum K: String, CodingKey { case on, text, button, tip, value }
    var drawn: Bool { !text.isEmpty && !button.isEmpty }
}
struct DReviewReply: Decodable { var review: DReviewBar? }
/// What a new thread will run with, chosen before it exists.
struct DNewThreadChoice: Equatable {
    var provider: String?; var model: String?; var effort: String?; var runtime: String?; var speed: String?
    var params: [String: Any] { var p: [String: Any] = [:]; if let provider { p["provider"] = provider }; if let model { p["model"] = model }; if let effort { p["effort"] = effort }; if let runtime { p["runtime"] = runtime }; if let speed { p["speed"] = speed }; return p }
    /// What `thread.create` is told: what was picked, and nothing for the rest, which is then the hub's default as on the desktop. An empty model is a pick too: the picker's "default".
    var sent: [String: Any] { params.filter { $0.key == "model" || ($0.value as? String)?.isEmpty == false } }
    init() {}
    init(kept p: [String: String]) { provider = p["provider"]; model = p["model"]; effort = p["effort"]; runtime = p["runtime"]; speed = p["speed"] }
    mutating func set(_ action: String, _ value: String) {
        switch action {
        case "provider": provider = value; model = ""; effort = ""; speed = ""
        case "model": model = value
        case "effort": effort = value
        case "speed": speed = value
        default: runtime = value
        }
    }
}
struct DMention: Decodable, Identifiable {
    var sigil: String; var mid: String; var label: String; var detail: String; var id: String { sigil + mid }
    var word: String   // what goes in the draft, the desktop's word (`>bom-review`, `%demo`): what /give and the reference cards read; "" from an older hub
    var online: Bool?
    var local: Bool
    enum CodingKeys: String, CodingKey { case sigil, id, label, detail, word, online, local }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); sigil = c.str(.sigil); mid = c.str(.id); label = c.str(.label); detail = c.str(.detail); word = c.str(.word); online = try? c.decode(Bool.self, forKey: .online); local = c.bool(.local) }
    /// The word a pick puts in the draft: the hub's `word`, else (an older hub) the sigil and the name.
    var written: String { !word.isEmpty ? word : sigil + ((sigil == "@" || sigil == "#" || sigil == "&" || sigil == "$") ? label : mid) }
}
struct DMentions: Decodable { var items: [DMention]
    enum CodingKeys: String, CodingKey { case items }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); items = (try? c.decode([DMention].self, forKey: .items)) ?? [] } }

/// `update.status`: the hub decides the words; a phone only shows them.
struct DUpdate: Decodable { let current: String; let channel: String; let line: String; let canCheck: Bool }

/// `fleet.update.status` / `fleet.update.start` / `fleet.update.settings`
struct DFleetProviderItem: Decodable, Identifiable {
    let id: String; let title: String; let state: String; let oldVersion: String; let newVersion: String; let note: String; let retryable: Bool
}
struct DFleetAppItem: Decodable {
    let state: String; let channel: String; let oldVersion: String; let newVersion: String; let note: String; let activeTurns: Int; let retryable: Bool
}
struct DFleetMachineItem: Decodable, Identifiable {
    let id: String; let name: String; let isLocal: Bool; let kind: String; let os: String; let online: Bool; let state: String; let note: String
    let app: DFleetAppItem; let providers: [DFleetProviderItem]
}
struct DFleetSilentStatus: Decodable {
    let appEnabled: Bool; let providersEnabled: Bool; let peersEnabled: Bool; let lastCheckedAt: UInt64; let lastUpdatedAt: UInt64; let deferredReason: String; let summaryLine: String
}
struct DFleetSummary: Decodable {
    let totalMachines: Int; let onlineMachines: Int; let offlineMachines: Int; let updated: Int; let upToDate: Int; let waitingIdle: Int; let failed: Int; let inProgress: Int
}
struct DFleetUpdateSnapshot: Decodable {
    let runId: String; let running: Bool; let cancelled: Bool; let startedAt: UInt64; let finishedAt: UInt64
    let summary: DFleetSummary; let machines: [DFleetMachineItem]; let silent: DFleetSilentStatus
}
struct DFleetStartReply: Decodable { let state: DFleetUpdateSnapshot; let deduped: Bool }
// A thread's background work and locks (thread.work, the "work" push): the rows the hub decides, each with what its button sends.
struct DWorkRow: Decodable, Hashable { let title, kind, state, doing: String; let act, value, label: String?; var key: String? = nil; var meta: String? = nil; var detail: DWorkDetail? = nil
    /// a subagent's row names it (`key`, with its drill-down): a tap opens its view (feature subview)
    var subKey: String { detail != nil ? key ?? "" : "" }
}
struct DWorkDetail: Decodable, Hashable {}
/// One subagent's own view (feature subview: `thread.sub`, the `sub` push): its head as its panel row says it, and its steps as entries, oldest first.
struct DSubView: Decodable, Equatable {
    var key, thread, title, state, meta, took, place, ask, outcome: String
    var live: Bool; var act, value, label: String?; var more: Int; var entries: [DEntry]
    enum CodingKeys: String, CodingKey { case key, thread, title, state, meta, took, place = "where", ask, outcome, live, act, value, label, more, entries }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        key = c.str(.key); thread = c.str(.thread); title = c.str(.title); state = c.str(.state); meta = c.str(.meta); took = c.str(.took); place = c.str(.place); ask = c.str(.ask); outcome = c.str(.outcome)
        live = (try? c.decode(Bool.self, forKey: .live)) ?? false; act = try? c.decode(String.self, forKey: .act); value = try? c.decode(String.self, forKey: .value); label = try? c.decode(String.self, forKey: .label)
        more = (try? c.decode(Int.self, forKey: .more)) ?? 0; entries = (try? c.decode([DEntry].self, forKey: .entries)) ?? []
    }
}
struct DSubViewReply: Decodable { let view: DSubView? }
struct DSubRoute: Hashable { let thread: String; let key: String }
/// The designated home machine for Bub and shared state (docs/PHONE-DATA.md, The home).
struct DHomeMoving: Codable, Equatable {
    let to: String
    let state: String
    let step: String?
    let note: String?
    let done: Int?
    let total: Int?
    var progress: Double? {
        guard state == "moving", let done, let total, total > 0 else { return nil }
        return min(max(Double(done) / Double(total), 0), 1)
    }
}
struct DHome: Codable, Equatable {
    let kind: String
    let id: String
    let name: String
    let online: Bool
    let awaySince: Int64?
    let queuedCount: Int
    let canMoveHere: Bool
    let moving: DHomeMoving?
    enum CodingKeys: String, CodingKey { case kind, id, name, online, awaySince, queuedCount, canMoveHere, moving }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        kind = c.str(.kind); id = c.str(.id); name = c.str(.name)
        online = (try? c.decode(Bool.self, forKey: .online)) ?? true
        awaySince = try? c.decode(Int64.self, forKey: .awaySince)
        queuedCount = (try? c.decode(Int.self, forKey: .queuedCount)) ?? 0
        canMoveHere = (try? c.decode(Bool.self, forKey: .canMoveHere)) ?? false
        moving = try? c.decode(DHomeMoving.self, forKey: .moving)
    }
    func awayLine() -> (text: String, isError: Bool)? {
        if let mv = moving {
            if mv.state == "moving" {
                let step = mv.step ?? ""
                return (step.isEmpty ? Tr.home_moving(to: mv.to) : Tr.home_moving_step(to: mv.to, step: step), false)
            }
            if mv.state == "failed" {
                let note = mv.note ?? ""
                return (note.isEmpty ? Tr.k("home.move.failed") : Tr.home_move_failed_note(note: note), true)
            }
        }
        guard !online else { return nil }
        let n = name.isEmpty ? "home" : name
        let time: String? = awaySince.flatMap { ms -> String? in
            guard ms > 0 else { return nil }
            let fmt = DateFormatter(); fmt.timeZone = .current; fmt.dateFormat = "HH:mm"
            return fmt.string(from: Date(timeIntervalSince1970: Double(ms) / 1000.0))
        }
        switch (time, queuedCount > 0) {
        case (let tm?, true): return (Tr.home_away_since_queued(name: n, time: tm, n: String(queuedCount)), false)
        case (let tm?, false): return (Tr.home_away_since(name: n, time: tm), false)
        case (nil, true): return (Tr.home_away_queued(name: n, n: String(queuedCount)), false)
        case (nil, false): return (Tr.home_away(name: n), false)
        }
    }
}
struct DMemoryConflicts: Decodable, Equatable {
    let uid: String
    let conflicts: [DMemoryConflict]
}

struct DMemoryConflict: Decodable, Equatable, Identifiable {
    struct Version: Decodable, Equatable {
        let rn: String
        let preview: String
        let at: Double?

        var timeLabel: String? {
            guard let at, at > 0 else { return nil }
            return Tr.dateTime(ms: at < 100_000_000_000 ? at * 1000 : at)
        }

        private enum CodingKeys: String, CodingKey { case rn, value, at }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            rn = try c.decode(String.self, forKey: .rn)
            at = try c.decodeIfPresent(Double.self, forKey: .at)
            let value = try c.decodeIfPresent(DJSON.self, forKey: .value)?.value
            if let text = value as? String { preview = text }
            else if let value, let data = WireJSON.data(value) { preview = String(decoding: data, as: UTF8.self) }
            else { preview = "" }
        }
    }

    struct Choice: Decodable, Equatable, Identifiable {
        let id: String
        let rn: String
        let label_key: String
        let args: [DPresenceArg]

        var label: String? { DPresenceArg.line(label_key, values: DPresenceArg.vars(args)) }
    }

    let key: String
    let label_key: String
    let args: [DPresenceArg]
    let versions: [Version]
    let allowed_actions: [Choice]
    var id: String { key }

    var prompt: String? { DPresenceArg.line(label_key, values: DPresenceArg.vars(args)) }
    var choices: [Choice] {
        allowed_actions.filter { choice in
            choice.id == "keep_version" && choice.label != nil && versions.contains { $0.rn == choice.rn }
        }
    }

    var visible: Bool { prompt != nil && choices.count >= 2 }
}

/// A bot's presence (feature `presence`, docs/PHONE-DATA.md): where it lives, where it works and its one line. The hub names the line by
/// catalog key (`label_key`) with its values (`args`); this app says it in its own language. Nothing here is decided by the phone.
struct DPresenceAction: Decodable, Equatable { let id: String; let label_key: String }
struct DPresenceHome: Decodable, Equatable {
    let mid: String; let name: String; let kind: String; let here: Bool; let online: Bool
    enum CodingKeys: String, CodingKey { case mid, name, kind, here, online }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        mid = c.str(.mid); name = c.str(.name); kind = c.str(.kind)
        here = (try? c.decode(Bool.self, forKey: .here)) ?? false; online = (try? c.decode(Bool.self, forKey: .online)) ?? true
    }
}
struct DPresenceMove: Decodable, Equatable {
    let state: String; let phase: String; let done: Int?; let total: Int?
    enum CodingKeys: String, CodingKey { case state, phase, done, total }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        state = c.str(.state); phase = c.str(.phase)
        done = try? c.decode(Int.self, forKey: .done)
        total = try? c.decode(Int.self, forKey: .total)
    }
    var progress: Double? {
        guard state == "moving", let done, let total, total > 0 else { return nil }
        return min(max(Double(done) / Double(total), 0), 1)
    }
}
struct DPresence: Decodable, Equatable {
    let bid: String; let name: String; let home: DPresenceHome?
    let state: String; let labelKey: String; let args: [DPresenceArg]; let tone: String; let attention: Bool
    let actions: [DPresenceAction]; let revision: String; let move: DPresenceMove?
    enum CodingKeys: String, CodingKey { case bid, name, home, state, label_key, args, tone, attention, allowed_actions, revision, move }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        bid = c.str(.bid); name = c.str(.name); home = try? c.decode(DPresenceHome.self, forKey: .home)
        state = c.str(.state); labelKey = c.str(.label_key); tone = c.str(.tone); revision = c.str(.revision)
        args = (try? c.decode([DPresenceArg].self, forKey: .args)) ?? []
        attention = (try? c.decode(Bool.self, forKey: .attention)) ?? false
        actions = (try? c.decode([DPresenceAction].self, forKey: .allowed_actions)) ?? []
        move = try? c.decode(DPresenceMove.self, forKey: .move)
    }
    var moveProgress: Double? { move?.progress }
    /// The line to draw, nil while there is nothing to know or for a key this build has no words for (never a key on screen).
    func line() -> (text: String, isError: Bool)? {
        guard attention, !labelKey.isEmpty else { return nil }
        return Tr.said(labelKey, DPresenceArg.vars(args)).map { ($0, tone == "bad") }
    }
    func offers(_ id: String) -> Bool { actions.contains { $0.id == id } }
    /// Where the bot lives, with what that machine is: "Desktop (this computer)", "cloud-vm (Cloud VM)".
    var whereText: String {
        guard let h = home else { return "" }
        if h.here { return Tr.f("presence.home.here", ["home": h.name]) }
        // the kind's word by a key made at run time (the hub names the kind); a kind this build has no word for draws the name alone
        let kindKey = "presence.kind." + h.kind
        let kind = Tr.k(kindKey)
        return kind == kindKey ? h.name : Tr.f("presence.home.kind", ["home": h.name, "kind": kind])
    }
}
/// The fleet bar (feature `fleet`, docs/PHONE-DATA.md): which version the person's machines are on, as a catalog key and values.
/// Nil from the hub for one machine. Drawn as one quiet line; nothing for a key this build cannot say or a line left with a hole.
struct DFleet: Decodable, Equatable {
    let labelKey: String; let args: [DPresenceArg]; let tone: String
    /// The line only says every machine is on one version: the home screen leaves it to Settings and draws every other line.
    let calm: Bool
    enum CodingKeys: String, CodingKey { case label_key, args, tone, calm }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        labelKey = c.str(.label_key); tone = c.str(.tone); args = (try? c.decode([DPresenceArg].self, forKey: .args)) ?? []
        calm = (try? c.decode(Bool.self, forKey: .calm)) ?? (labelKey == "fleet.current")
    }
    func line() -> (text: String, attention: Bool)? {
        return Tr.said(labelKey, DPresenceArg.vars(args)).map { ($0, tone == "attention") }
    }
}
/// The second-machine prompt (feature `secondmachine`, docs/PHONE-DATA.md): a machine paired after the bot got its home, and the question
/// whether the bot may run builds and tools there. A Needs-you item; the hub names every word by key and the phone decides nothing.
struct DSecondPrompt: Decodable, Equatable {
    let labelKey: String; let hintKey: String; let args: [DPresenceArg]; let targetMid: String
    let actions: [DPresenceAction]; let revision: String
    enum CodingKeys: String, CodingKey { case label_key, settings_hint_key, args, target_mid, allowed_actions, revision }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        labelKey = c.str(.label_key); hintKey = c.str(.settings_hint_key); targetMid = c.str(.target_mid); revision = c.str(.revision)
        args = (try? c.decode([DPresenceArg].self, forKey: .args)) ?? []
        actions = (try? c.decode([DPresenceAction].self, forKey: .allowed_actions)) ?? []
    }
    struct Button: Equatable, Identifiable { let id: String; let label: String; let primary: Bool }
    struct Card: Equatable { let lines: [String]; let buttons: [Button]; let hint: String? }
    /// What is drawn: the sentence line by line (the catalog breaks it between its two sentences), the buttons the hub offers that this
    /// build has words for (Allow is the primary one), and the hint. Nil, and nothing drawn, for a sentence this build cannot say whole or
    /// with nothing to press.
    var card: Card? {
        guard !targetMid.isEmpty, let text = Tr.said(labelKey, DPresenceArg.vars(args)) else { return nil }
        let buttons = actions.compactMap { a -> Button? in
            guard a.id == "allow_tools" || a.id == "not_now", let label = Tr.said(a.label_key) else { return nil }
            return Button(id: a.id, label: label, primary: a.id == "allow_tools")
        }
        guard !buttons.isEmpty else { return nil }
        return Card(lines: text.components(separatedBy: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }, buttons: buttons, hint: Tr.said(hintKey))
    }
}
/// `prompt.second_machine.act`'s answer: what was decided for that machine, and the next prompt (none: null).
struct DSecondPromptReply: Decodable { let mid: String?; let decision: String?; let prompt: DSecondPrompt? }
/// The Cloud VM's price before it is made (`costCard` on a Machines row, docs/PHONE-DATA.md): one catalog line, its prices as money in
/// minor units that this phone writes. Only stated: the row's own button is the press.
struct DCostCard: Decodable, Equatable {
    let labelKey: String; let args: [DPresenceArg]
    enum CodingKeys: String, CodingKey { case label_key, args }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        labelKey = c.str(.label_key); args = (try? c.decode([DPresenceArg].self, forKey: .args)) ?? []
    }
    /// The two lines: the specs and prices, then who bills (the catalog line breaks there). Nil for a line this build cannot say whole.
    var lines: (price: String, billing: String?)? {
        var vars = DPresenceArg.vars(args)
        // the memory is sent as a bare count of gigabytes: with its unit, as the desktop and the web client write it
        if let m = vars["memory"], Double(m) != nil { vars["memory"] = m + " GB" }
        guard let text = Tr.said(labelKey, vars) else { return nil }
        let parts = text.components(separatedBy: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard let first = parts.first else { return nil }
        return (first, parts.count > 1 ? parts.dropFirst().joined(separator: " ") : nil)
    }
}
/// `presence.act`'s answer: the presence after it, and `stale` when the press was on a state that had changed (nothing was done).
struct DPresenceActReply: Decodable { let stale: Bool?; let presence: DPresence? }
struct DThreadOpenReply: Decodable {
    let sub: Int
    let thread: DThread?
    let ids: [String]?
    let entries: [DEntry]
    let hasNext: Bool
    let next: String?
    let work: DWorkReply?
    let queue: DQueueReply?
    let h: [String: String]?
    let seq: UInt64?
    let epoch: String?
    let unchanged: Bool
    /// the paragraphs of a reply still being written (feature `paras`)
    struct Para: Decodable { let id, text: String }
    let paras: [Para]
    enum CodingKeys: String, CodingKey { case sub, thread, ids, entries, next, work, queue, h, seq, epoch, unchanged, paras }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        sub = (try? c.decode(Int.self, forKey: .sub)) ?? 0
        thread = try? c.decode(DThread.self, forKey: .thread)
        ids = try? c.decode([String].self, forKey: .ids)
        entries = (try? c.decode([DEntry].self, forKey: .entries)) ?? []
        hasNext = c.contains(.next)
        next = try? c.decode(String.self, forKey: .next)
        work = try? c.decode(DWorkReply.self, forKey: .work)
        queue = try? c.decode(DQueueReply.self, forKey: .queue)
        h = try? c.decode([String: String].self, forKey: .h)
        seq = try? c.decode(UInt64.self, forKey: .seq)
        epoch = try? c.decode(String.self, forKey: .epoch)
        unchanged = (try? c.decode(Bool.self, forKey: .unchanged)) ?? false
        paras = (try? c.decode([Para].self, forKey: .paras)) ?? []
    }
}
/// A long result shows three lines until tapped (the desktop's subview.rs `result_lines`).
func dSubResultLines(_ text: String, open: Bool) -> (String, Bool) {
    let ls = text.components(separatedBy: "\n"); if open || ls.count <= 3 { return (text, false) }
    return (ls.prefix(3).joined(separator: "\n"), true)
}
struct DWork: Decodable { let word: String; let live: Int; let rows: [DWorkRow] }
struct DWorkReply: Decodable { let subs: DWork? }
// Who holds a lock (locks.list, the "locks" push): `line` is the hub's words for it.
struct DLock: Decodable, Identifiable { let name, holder, thread, line: String; let waiting: Int; var id: String { name } }
struct DLocks: Decodable { let locks: [DLock] }

/// The GitHub star suggestion while the hub says it is out and undecided (feature "star", native/host/src/state/star.rs). The hub decides
/// when; the app shows exactly this: from star.offer at every (re)connect, and from a `{"t":"star","offer"}` frame (null hides it).
struct DStarOffer: Codable, Equatable {
    var token: String; var text: String; var url: String; var label: String
    /// the repository the card names and the line on why stars help (an older hub sends neither)
    var repo: String?; var why: String?
    var valid: DStarOffer? { !token.isEmpty && !text.isEmpty && url.hasPrefix("https://") ? self : nil }
    /// where the card says the repository is: the address without its scheme
    var place: String { if let r = repo, !r.isEmpty { return "github.com/" + r }; return url.hasPrefix("https://") ? String(url.dropFirst(8)) : url }
    static func of(_ o: Any?) -> DStarOffer? {
        guard let d = o as? [String: Any] else { return nil }
        let g = { (k: String) in d[k] as? String ?? "" }
        return DStarOffer(token: g("token"), text: g("text"), url: g("url"), label: g("label"), repo: g("repo"), why: g("why")).valid
    }
    /// The card is drawn at a pause: an offer, no turn running, nothing typed (docs/PHONE-DATA.md, as the desktop's star::due).
    static func due(_ s: DStarOffer?, running: Bool, typing: Bool) -> Bool { s != nil && !running && !typing }
}
struct DStarReply: Decodable { var offer: DStarOffer? }

/// The one-time telemetry notice while the hub says so (feature "telemetryNotice", docs/PHONE-DATA.md): from telemetry.notice at every
/// (re)connect, and from a `{"t":"telemetry.notice","notice"}` frame (null hides it). `off` and `settings` are the buttons' labels.
struct DTelemetryNotice: Codable, Equatable {
    var token: String; var text: String; var off: String; var settings: String
    var valid: DTelemetryNotice? { !token.isEmpty && !text.isEmpty ? self : nil }
    static func of(_ o: Any?) -> DTelemetryNotice? {
        guard let d = o as? [String: Any] else { return nil }
        let g = { (k: String) in d[k] as? String ?? "" }
        return DTelemetryNotice(token: g("token"), text: g("text"), off: g("off"), settings: g("settings")).valid
    }
    /// telemetry.notice.act's params: shown, close or off
    static func act(_ token: String, _ action: String) -> [String: Any] { ["token": token, "action": action] }
    init(token: String, text: String, off: String, settings: String) { self.token = token; self.text = text; self.off = off; self.settings = settings }
    // a field the hub leaves out is empty, as `of` reads it
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        let g = { (k: CodingKeys) in (try? c.decodeIfPresent(String.self, forKey: k)) ?? "" }
        self.init(token: g(.token), text: g(.text), off: g(.off), settings: g(.settings))
    }
}
struct DTelemetryNoticeReply: Decodable { var notice: DTelemetryNotice? }

/// Hub notice shown when zero AI providers / accounts are configured or signed in.
struct DNoProvider: Equatable {
    let reason: String, head: String, text: String, button: String, url: String
    static func of(_ v: Any?) -> DNoProvider? {
        var obj = v as? [String: Any]
        if obj == nil, let s = v as? String, !s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           let d = s.data(using: .utf8) {
            obj = (try? JSONSerialization.jsonObject(with: d)) as? [String: Any]
        }
        guard let o = obj, let head = (o["head"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !head.isEmpty else { return nil }
        return DNoProvider(
            reason: o["reason"] as? String ?? "",
            head: head,
            text: o["text"] as? String ?? "",
            button: o["button"] as? String ?? "",
            url: o["url"] as? String ?? "backplane://settings/accounts"
        )
    }
    static func isSendError(_ msg: String) -> Bool { msg.hasPrefix("No AI provider connected yet.") }
}
