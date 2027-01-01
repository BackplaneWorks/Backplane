import Foundation

// What the sidebar's sections hold, as the hub sends them: sections, rows, folders, chips and buttons. Foundation only: DataModels.swift names these
// (a bot's rows), and the tests compile both without the app. Their views are in DataSections.swift.

/// One PR or commit reference chip attached to a thread/swarm row (`refs`).
struct DSecRef: Codable, Equatable, Identifiable {
    var label: String; var url: String
    var id: String { label + "|" + url }
    enum CodingKeys: String, CodingKey { case label, url }
    init(label: String, url: String) { self.label = label; self.url = url }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        label = c.str(.label); url = c.str(.url)
    }
}

/// One hub-supplied action button (section headAction e.g. "Settle 3" / "Undo 5", or due-wait row inline actions "Resume" / "+3 days").
struct DSecAction: Codable, Equatable, Identifiable {
    var label: String; var action: String; var value: String; var hint: String; var names: String; var icon: String
    var id: String { action + "|" + value + "|" + label }
    enum CodingKeys: String, CodingKey { case label, action, value, hint, names, icon }
    init(label: String, action: String, value: String, hint: String = "", names: String = "", icon: String = "") {
        self.label = label; self.action = action; self.value = value; self.hint = hint; self.names = names; self.icon = icon
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        label = c.str(.label); action = c.str(.action); value = c.str(.value); hint = c.str(.hint); names = c.str(.names); icon = c.str(.icon)
    }
}

/// A folder of a project (the hub's `folders` of a project row): a thread filed in one is in the folder's `threads`, not in the project's.
struct DSecFolder: Codable, Identifiable, Equatable {
    var id: String; var title: String; var count: Int; var open: Bool; var threads: [DSecRow]
    enum CodingKeys: String, CodingKey { case id, title, count, open, threads }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.str(.id); title = c.str(.title); count = c.int(.count); open = c.bool(.open); threads = (try? c.decode([DSecRow].self, forKey: .threads)) ?? []
    }
}
/// One row of a section: a thread (kind "threads"), a project with its visible threads under it (kind "projects"), or an agenda item (kind "agenda").
struct DSecRow: Codable, Identifiable, Equatable {
    var id: String; var title: String
    // a thread's
    var word: String; var say: String; var want: String; var ago: String; var machine: String; var mark: DMark?; var project: String; var projectKey: String; var off: Bool; var nav: String; var pinned: Bool; var hide: String
    // a project's
    var kind: String
    var key: String; var running: Int; var needsCount: Int; var threads: [DSecRow]; var icon: String; var css: String; var dots: [DSecDot]; var more: Int
    /// a project's threads with no row under it (finished ones, on its page): counted on its row so none seems lost
    var rest: Int = 0
    /// its menu (SectionMenu.swift), the hub's; an older hub sends none
    var menu: [DMenuItem]
    /// the fold the hub keeps for a project row (`sidebar.fold.<key>`): the action its chevron sends, folded now, the rows it hides or would hide
    var fold: String; var folded: Bool; var under: Int
    /// a swarm row's: what it wants of the person, one line and its buttons (the hub's present/swarm_need.rs); nil when it wants nothing
    var need: DSwarmNeed?
    /// its status as a word (the hub's `label` and `tone`: bad, run, wait, ok; an older hub sends none and `pill` reads `word` and `want`)
    var label: String; var badgeTone: String
    /// the spans it can be snoozed for (`row-snooze` with an option's value), the thread one press settles, and a snoozed row's wake value
    var snooze: [DSnoozeOpt]; var settle: String; var wake: String
    /// a project with a board in its folder
    var hasBoard: Bool
    /// thread provider id (e.g. claude, codex, antigravity)
    var provider: String
    /// collapsed-by-default Done (N) fold under a project
    var doneCount: Int; var doneOpen: Bool; var doneToggle: String; var done: [DSecRow]
    /// the project's folders, between its threads and Done
    var folders: [DSecFolder]
    /// none under a folded project (the hub sends none then)
    var shownFolders: [DSecFolder] { folded ? [] : folders }
    /// the project's plain rooms, above its threads with its swarms (an older hub sends none and lists them all in Crew)
    var rooms: [DRoom]
    /// none under a folded project (the hub sends none then)
    var shownRooms: [DRoom] { folded ? [] : rooms }
    /// a settled thread in a folder: it stays there, dimmed
    var faded: Bool
    /// high-signal Inbox fields: concrete detail line, PR/commit refs, check status, next decision, model, swarm counts, agenda schedule/status
    var detail: String; var refs: [DSecRef]; var checks: String; var next: String; var model: String
    var members: Int; var working: Int; var when: String; var status: String
    /// lifecycle fields: unread finished result, due-wait project page & inline actions, project age (>=3d), wait tag/when/over, settleReady
    var unread: Bool; var page: String; var actions: [DSecAction]
    var age: String; var waitTag: String; var waitWhen: String; var waitOver: Bool; var settleReady: Bool; var settleAction: String
    /// the hub's status glyph (present/sections.rs `glyph`: asks, works, finished, failed, waits), what a finished row did (`tip`), and whether it is a project-free chat
    var glyph: String; var tip: String; var chat: Bool
    enum CodingKeys: String, CodingKey { case rooms, glyph, tip, chat, id, title, word, say, want, ago, machine, mark, project, projectKey, off, nav, pinned, hide, kind, key, running, needsCount, threads, icon, css, dots, more, rest, menu, fold, folded, under, need, label, badgeTone = "tone", snooze, settle, wake, hasBoard, provider, doneCount, doneOpen, doneToggle, done, folders, faded, detail, refs, checks, next, model, members, working, when, status, unread, page, actions, age, waitTag, waitWhen, waitOver, settleReady, settleAction }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.str(.id); title = c.str(.title); word = c.str(.word); say = c.str(.say); want = c.str(.want); ago = c.str(.ago); machine = c.str(.machine)
        mark = try? c.decode(DMark.self, forKey: .mark); project = c.str(.project); projectKey = c.str(.projectKey); off = c.bool(.off); nav = c.str(.nav); pinned = c.bool(.pinned); hide = c.str(.hide)
        kind = c.str(.kind); key = c.str(.key); running = c.int(.running); needsCount = c.int(.needsCount); threads = (try? c.decode([DSecRow].self, forKey: .threads)) ?? []
        icon = c.str(.icon); css = c.str(.css); dots = (try? c.decode([DSecDot].self, forKey: .dots)) ?? []; more = c.int(.more); rest = c.int(.rest)
        menu = (try? c.decode([DMenuItem].self, forKey: .menu)) ?? []
        fold = c.str(.fold); folded = c.bool(.folded); under = c.int(.under)
        need = kind == "swarm" ? DSwarmNeed.of(c, .need) : nil
        label = c.str(.label); badgeTone = c.str(.badgeTone); snooze = (try? c.decode([DSnoozeOpt].self, forKey: .snooze)) ?? []; settle = c.str(.settle); wake = c.str(.wake)
        hasBoard = c.bool(.hasBoard); provider = c.str(.provider)
        doneCount = c.int(.doneCount); doneOpen = c.bool(.doneOpen); doneToggle = c.str(.doneToggle); done = (try? c.decode([DSecRow].self, forKey: .done)) ?? []
        folders = (try? c.decode([DSecFolder].self, forKey: .folders)) ?? []; faded = c.bool(.faded); rooms = (try? c.decode([DRoom].self, forKey: .rooms)) ?? []
        detail = c.str(.detail); refs = (try? c.decode([DSecRef].self, forKey: .refs)) ?? []; checks = c.str(.checks); next = c.str(.next); model = c.str(.model)
        members = c.int(.members); working = c.int(.working); when = c.str(.when); status = c.str(.status)
        unread = c.bool(.unread); page = c.str(.page); actions = (try? c.decode([DSecAction].self, forKey: .actions)) ?? []
        age = c.str(.age); waitTag = c.str(.waitTag); waitWhen = c.str(.waitWhen); waitOver = c.bool(.waitOver); settleReady = c.bool(.settleReady); settleAction = c.str(.settleAction)
        glyph = c.str(.glyph); tip = c.str(.tip); chat = c.bool(.chat)
    }
    var isProject: Bool { !key.isEmpty }
    /// a chevron on the row: something is under it, or it is folded (an older hub sends no fold)
    var canFold: Bool { !fold.isEmpty && (folded || under > 0) }
    /// a live swarm's row (`kind` swarm): it opens the swarm's page, its room
    var swarmRoom: String? { kind == "swarm" ? (nav.hasPrefix("@room:") ? String(nav.dropFirst(6)) : nil) : nil }
    /// the row's status, a word with its icon; nil for a thread with nothing to say
    var pill: HomePill? { isProject ? nil : Home.pill(label: label, tone: badgeTone, word: word, want: want) }
}
struct DSecDot: Codable, Equatable { var short: String; var here: Bool; var dim: Bool
    enum CodingKeys: String, CodingKey { case short, here, dim }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); short = c.str(.short); here = c.bool(.here); dim = c.bool(.dim) } }
struct DSection: Codable, Identifiable, Equatable {
    var id: String; var kind: String; var tab: String; var title: String; var count: Int; var more: Int; var fold: Bool; var open: Bool; var toggle: String; var group: String; var rename: Bool; var rows: [DSecRow]
    var summary: String; var summaryTone: String; var headAction: DSecAction?; var glyph: String
    enum CodingKeys: String, CodingKey { case id, kind, tab, title, count, more, fold, open, toggle, group, rename, rows, summary, summaryTone, headAction, glyph }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = c.str(.id); kind = c.str(.kind); tab = c.str(.tab); title = c.str(.title); count = c.int(.count); more = c.int(.more); fold = c.bool(.fold); open = c.bool(.open); toggle = c.str(.toggle)
        group = c.str(.group); rename = c.bool(.rename); rows = (try? c.decode([DSecRow].self, forKey: .rows)) ?? []
        summary = c.str(.summary); summaryTone = c.str(.summaryTone); headAction = try? c.decode(DSecAction.self, forKey: .headAction); glyph = c.str(.glyph)
    }
}
