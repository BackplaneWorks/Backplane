import SwiftUI

// The sidebar's sections (docs/ALWAYS-ON.md section 8, the hub's present/sections.rs through data/1 `sidebar.sections`): Needs you, Pinned,
// Active, the groups (by git owner, then folder) and Quiet. The hub decides what is in each; the app draws them as they come.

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
/// The hub's glyph names (present/sections.rs `glyph`, `section_glyph`) as SF Symbols; an unknown one is the circle.
func dGlyphSymbol(_ name: String) -> String {
    switch name {
    case "circle-alert": "exclamationmark.circle"; case "circle-x": "xmark.circle"; case "circle-pause": "pause.circle"; case "circle-play": "play.circle"
    case "circle-check": "checkmark.circle"; case "user": "person.crop.circle"; case "message-square": "bubble.left"; case "radio": "dot.radiowaves.left.and.right"
    case "clock": "clock"; case "layers": "square.3.layers.3d"; case "bell": "bell"; case "archive": "archivebox"; case "pin": "pin"
    case "history": "clock.arrow.circlepath"; case "moon": "moon"; case "folder": "folder"; case "check": "checkmark"
    default: "circle"
    }
}
/// A glyph's colour by a row's tone (asks red, works blue, waits amber, finished green, the rest dim).
func dGlyphColor(_ tone: String) -> Color { switch tone { case "bad": BackplaneDesign.bad; case "run": BackplaneDesign.accent; case "wait": BackplaneDesign.warn; case "ok": BackplaneDesign.ok; default: BackplaneDesign.dim } }
/// A head's glyph tone by its list (as the desktop's `head_token`).
func dHeadTone(_ id: String) -> String { switch id { case "needs": "bad"; case "running": "run"; case "waiting": "wait"; case "recent": "ok"; default: "" } }
struct DGroupTo: Codable, Equatable { var value: String; var label: String
    enum CodingKeys: String, CodingKey { case value, label }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); value = c.str(.value); label = c.str(.label) } }
struct DProjectPage: Decodable, Equatable { var key: String; var sections: [DSection]; var rooms: [DRoom]
    enum CodingKeys: String, CodingKey { case key, sections, rooms }
    init(from d: Decoder) throws { let c = try d.container(keyedBy: CodingKeys.self); key = c.str(.key); sections = (try? c.decode([DSection].self, forKey: .sections)) ?? []; rooms = (try? c.decode([DRoom].self, forKey: .rooms)) ?? [] } }
struct DSections: Decodable { var sections: [DSection]; var groupsTo: [DGroupTo]; var tabs: [DSideTab]; var page: DProjectPage?; var machines: [DChip]?
    enum CodingKeys: String, CodingKey { case sections, groupsTo, tabs, sideTabs, page, machines }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        sections = (try? c.decode([DSection].self, forKey: .sections)) ?? []
        groupsTo = (try? c.decode([DGroupTo].self, forKey: .groupsTo)) ?? []
        tabs = (try? c.decode([DSideTab].self, forKey: .tabs)) ?? (try? c.decode([DSideTab].self, forKey: .sideTabs)) ?? []
        page = try? c.decode(DProjectPage.self, forKey: .page)
        machines = try? c.decode([DChip].self, forKey: .machines)
    }
}
// (here, beside DSections: DataModels.swift is compiled without this file by the wire test, scripts/mobile/ios-unit-tests.sh)
struct DShellSyncReply: Decodable {
    let sub: Int
    let projects: [DProject]?
    let threads: [DThread]?
    let removed: [String]?
    let sections: DSections?
    let h: [String: String]?
    let seq: UInt64?
    let epoch: String?
    let unchanged: Bool
    enum CodingKeys: String, CodingKey { case sub, projects, threads, removed, sections, h, seq, epoch, unchanged }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        sub = (try? c.decode(Int.self, forKey: .sub)) ?? 0
        projects = try? c.decode([DProject].self, forKey: .projects)
        threads = try? c.decode([DThread].self, forKey: .threads)
        removed = try? c.decode([String].self, forKey: .removed)
        sections = try? c.decode(DSections.self, forKey: .sections)
        h = try? c.decode([String: String].self, forKey: .h)
        seq = try? c.decode(UInt64.self, forKey: .seq)
        epoch = try? c.decode(String.self, forKey: .epoch)
        unchanged = (try? c.decode(Bool.self, forKey: .unchanged)) ?? false
    }
}
/// A project's page on the navigation stack: its key and name.
struct DProjectRoute: Hashable { var key: String; var title: String }

/// A section's head: its title, a count, optional faint summary, optional headAction button (e.g. "Settle 3"), and chevron when it folds.
struct DataSectionHead: View {
    @Environment(\.duoDense) private var dense
    let s: DSection; var onHeadAct: ((DSecAction) -> Void)? = nil; let toggle: () -> Void
    private var hasCountInTitle: Bool { s.title.contains("(\(s.count))") }
    private var summaryColor: Color {
        switch s.summaryTone { case "wait": BackplaneDesign.warn; case "ok": BackplaneDesign.ok; default: BackplaneDesign.faint }
    }
    var body: some View {
        HStack(spacing: 6) {
            Button(action: { if s.fold { toggle() } }) {
                HStack(spacing: 6) {
                    if !s.glyph.isEmpty { Image(systemName: dGlyphSymbol(s.glyph)).font(.system(size: 11, weight: .medium)).foregroundStyle(dGlyphColor(dHeadTone(s.id))).frame(width: 16).accessibilityHidden(true) }
                    Text(SidebarText.section(s.title, id: s.id).uppercased()).dmono(11, bold: s.id == "needs").foregroundStyle(s.id == "needs" ? BackplaneDesign.bad : BackplaneDesign.dim).lineLimit(1)
                    if (s.fold || s.kind == "threads" || s.kind == "agenda" || s.kind == "waiting") && !hasCountInTitle { Text("\(s.count)").dmono(11).foregroundStyle(BackplaneDesign.faint) }
                    if !s.summary.isEmpty { Text("· " + s.summary.components(separatedBy: " · ").map { Tr.t($0) }.joined(separator: " · ")).dmono(11).foregroundStyle(summaryColor).lineLimit(1).truncationMode(.tail) }
                    Spacer(minLength: 4)
                    if s.fold { Image(systemName: s.open ? "chevron.down" : "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(BackplaneDesign.dim) }
                }.frame(minHeight: s.fold ? 44 : dense ? 26 : 32).contentShape(Rectangle())
            }.buttonStyle(.plain)
            if let act = s.headAction, !act.label.isEmpty, let onHeadAct {
                Button(streamed(Tr.t(act.label))) { onHeadAct(act) }
                    .dui(13, weight: .semibold).foregroundStyle(BackplaneDesign.accent).lineLimit(1).fixedSize()
                    .padding(.horizontal, 6).frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
                    .buttonStyle(.plain).accessibilityIdentifier("data.section.headact." + s.id)
            }
        }.padding(.leading, dense ? 12 : 14).padding(.trailing, 12).padding(.top, dense ? 0 : 10).dChromeCap().accessibilityIdentifier("data.section." + s.id)
    }
}
extension Home {
    /// The Needs-you section's head with a prompt drawn under it: one more in its count. Every other section as the hub sent it.
    static func counted(_ s: DSection, prompt: Bool, conflicts: Int) -> DSection {
        guard s.id == "needs" else { return s }
        var out = s; out.count = needsBadge(s.count, prompt: prompt, conflicts: conflicts); return out
    }
}
/// The Needs-you head for a prompt when the hub lists nothing else that needs the person: the section's own head (its glyph, title and count).
struct DataPromptHead: View {
    let count: Int
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: dGlyphSymbol("circle-alert")).font(.system(size: 11, weight: .medium)).foregroundStyle(dGlyphColor(dHeadTone("needs"))).frame(width: 16).accessibilityHidden(true)
            Text(Tr.t("Needs you").uppercased()).dmono(11, bold: true).foregroundStyle(BackplaneDesign.bad).lineLimit(1)
            Text(verbatim: streamed("\(count)")).dmono(11).foregroundStyle(BackplaneDesign.faint)
            Spacer(minLength: 4)
        }.frame(minHeight: 32).padding(.leading, 14).padding(.trailing, 12).padding(.top, 10).dChromeCap()
            .accessibilityElement(children: .combine).accessibilityIdentifier("data.section.needs")
    }
}
/// The second-machine prompt as a Needs-you item (docs/PHONE-DATA.md): its sentence on two lines, Allow and Not now, and where to change
/// it later. A press answers the hub (`prompt.second_machine.act`); the item goes with the answer or the hub's push.
struct DataSecondPromptCard: View {
    let client: DataClient; let card: DSecondPrompt.Card
    @State private var busy = false
    @State private var error = ""
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "desktopcomputer").font(.system(size: 14, weight: .medium)).foregroundStyle(BackplaneDesign.bad)
                .frame(width: 18, height: 20).padding(.leading, 14).padding(.top, 8).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 3) {
                    ForEach(Array(card.lines.enumerated()), id: \.offset) { i, line in
                        Text(line).dui(15, weight: i == card.lines.count - 1 ? .semibold : .regular).foregroundStyle(BackplaneDesign.text)
                            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    }
                }.accessibilityElement(children: .combine).accessibilityIdentifier("data.prompt.second.text")
                HStack(spacing: 6) {
                    ForEach(card.buttons) { b in
                        Button(streamed(b.label)) { press(b.id) }.buttonStyle(DButton(primary: b.primary)).disabled(busy)
                            .accessibilityIdentifier(b.primary ? "data.prompt.second.allow" : "data.prompt.second.skip")
                    }
                    Spacer(minLength: 0)
                }.padding(.top, 8)
                if let hint = card.hint {
                    Text(hint).dui(12).foregroundStyle(BackplaneDesign.dim).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 8).accessibilityIdentifier("data.prompt.second.hint")
                }
                if !error.isEmpty { Text(error).dmono(11).foregroundStyle(BackplaneDesign.bad).lineLimit(2).padding(.top, 4).accessibilityIdentifier("data.prompt.second.error") }
            }.padding(.trailing, 12).padding(.top, 7).padding(.bottom, 10).frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.prompt.second")
    }
    private func press(_ action: String) {
        busy = true; error = ""
        Task {
            do { try await client.secondPromptAct(action) } catch { self.error = (error as? DError)?.message ?? error.localizedDescription }
            busy = false
        }
    }
}
struct DataMemoryConflictCard: View {
    let client: DataClient
    let card: DMemoryConflict
    @State private var busy = false
    @State private var failed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let prompt = card.prompt {
                Text(prompt).dui(15, weight: .semibold)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(Array(card.choices.enumerated()), id: \.element.rn) { index, choice in
                if let label = choice.label, let version = card.versions.first(where: { $0.rn == choice.rn }) {
                    VStack(alignment: .leading, spacing: 4) {
                        if let time = version.timeLabel {
                            Text(time).dui(12).foregroundStyle(BackplaneDesign.dim)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        if !version.preview.isEmpty {
                            Text(version.preview).dui(14).foregroundStyle(BackplaneDesign.dim)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Button(streamed(label)) { keep(choice.rn) }.buttonStyle(DButton()).disabled(busy)
                            .accessibilityIdentifier("data.memory.conflict.keep.\(index)")
                    }
                }
            }
            if failed {
                Text(Tr.k("gpui.c.kicad.try.again")).dui(12).foregroundStyle(BackplaneDesign.bad)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 14).padding(.vertical, 8)
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.memory.conflict")
    }

    private func keep(_ rn: String) {
        busy = true
        failed = false
        Task {
            defer { busy = false }
            do { try await client.keepMemoryVersion(key: card.key, rn: rn) }
            catch { failed = true }
        }
    }
}

/// Inline note section (e.g. `stale` / Idle): names idle projects + borderless 1-tap Settle button right in Focus.
struct DataNoteSection: View {
    let s: DSection; var onHeadAct: ((DSecAction) -> Void)? = nil
    var body: some View {
        HStack(spacing: 6) {
            if !s.glyph.isEmpty { Image(systemName: dGlyphSymbol(s.glyph)).font(.system(size: 11, weight: .medium)).foregroundStyle(BackplaneDesign.dim).frame(width: 16).accessibilityHidden(true) }
            Text(Tr.t(s.title).uppercased()).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
            if s.count > 0 { Text("\(s.count)").dmono(11).foregroundStyle(BackplaneDesign.faint) }
            if !s.summary.isEmpty {
                Text("· " + s.summary).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail)
            }
            Spacer(minLength: 6)
            if let act = s.headAction, !act.label.isEmpty, let onHeadAct {
                Button(streamed(Tr.t(act.label))) { onHeadAct(act) }
                    .dui(13, weight: .semibold).foregroundStyle(BackplaneDesign.accent).lineLimit(1).fixedSize()
                    .padding(.horizontal, 6).frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
                    .buttonStyle(.plain).accessibilityIdentifier("data.section.headact." + s.id)
            }
        }
        .padding(.leading, 14).padding(.trailing, 12).padding(.vertical, 6).frame(minHeight: 44)
        .dChromeCap().accessibilityIdentifier("data.section." + s.id)
    }
}
/// A row's status as a leading semantic dot + plain coloured word (no bordered pill box).
struct DStatusPill: View {
    let pill: HomePill; var dot = true
    private var color: Color { switch pill.tone { case "bad": BackplaneDesign.bad; case "run": BackplaneDesign.accent; case "ok": BackplaneDesign.ok; case "wait": BackplaneDesign.warn; default: BackplaneDesign.dim } }
    var body: some View {
        HStack(spacing: 5) {
            if dot { Circle().fill(color).frame(width: 6, height: 6) }
            Text(Tr.t(pill.label)).dui(12, weight: .medium).foregroundStyle(color).lineLimit(1)
        }
        .fixedSize().accessibilityElement(children: .combine)
    }
}
/// A thread row of a section: its title, under it where it is and when, and its status as a word at the right. One whose machine is off is
/// listed, dimmed, and opens nothing. A snoozed row (the hub's `wake`) says when it comes back.
struct DataSectionThread: View {
    let r: DSecRow; var indent: CGFloat = 14; var showProject = false; var faded = false; var sectionId = ""
    var onAct: ((String, String) -> Void)? = nil
    var onOpenProject: (() -> Void)? = nil
    let open: (String) -> Void
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.openURL) private var openURL
    @Environment(\.duoDense) private var duoDense
    private var dense: Bool { duoDense && !dynamicTypeSize.isAccessibilitySize }
    private var displayPill: HomePill? {
        if !r.wake.isEmpty { return HomePill(label: Tr.t("Snoozed"), tone: "dim", symbol: "clock") }
        guard let p = r.pill else { return nil }
        if sectionId == "running" { return HomePill(label: p.label, tone: "run", symbol: p.symbol) }
        return p
    }
    private var showDetail: Bool {
        r.kind != "wait" && sectionId != "running" && r.wake.isEmpty && !r.detail.isEmpty
    }
    private var meta: String {
        var parts: [String] = []
        if r.kind == "wait" {
            if !r.detail.isEmpty { parts.append(r.detail) }
        } else {
            if showProject && !r.project.isEmpty && onOpenProject == nil { parts.append(r.project) }
            if r.kind == "swarm" && r.members > 0 {
                parts.append(r.working > 0 ? "\(r.working)/\(r.members)" : "\(r.members)")
            }
        }
        if let m = r.mark { parts.append(dAway(m.short, m.away)) }
        return parts.joined(separator: " · ")
    }
    private var hasProjectBadge: Bool { !r.icon.isEmpty || !r.css.isEmpty }
    private var hasChatBadge: Bool { !hasProjectBadge && r.chat && showProject }
    private var hasLeadingMark: Bool { hasProjectBadge || hasChatBadge || !glyphName.isEmpty }
    private var timeText: String {
        if !r.wake.isEmpty { return Tr.mobile_snooze_wakes(time: r.ago) }
        return r.ago
    }
    private var detailColor: Color {
        (r.word == "needs" || r.word == "failed") ? BackplaneDesign.text : BackplaneDesign.dim
    }
    /// the glyph leading the row (the hub's, a clock on a snoozed or due-wait row), and its colour
    private var glyphName: String { !r.glyph.isEmpty ? r.glyph : (!r.wake.isEmpty || r.kind == "wait") ? "clock" : "" }
    private var glyphTone: String { r.kind == "wait" ? "wait" : !r.wake.isEmpty ? "" : (sectionId == "running" ? "run" : r.badgeTone) }
    var body: some View {
        HStack(alignment: .top, spacing: 10) {
        if hasProjectBadge {
            Group {
                if r.icon == "backplane" { BrandMark(size: 20) }
                else { Image(systemName: dataBadgeSymbol(r.icon)).font(.system(size: 18, weight: .medium)).foregroundStyle(Color(css: r.css) ?? BackplaneDesign.ok) }
            }.frame(width: 22, height: 22).padding(.leading, indent).padding(.top, dense ? 4 : 8).accessibilityIdentifier("data.section.badge." + r.id)
        } else if hasChatBadge {
            Image(systemName: "bubble.left").font(.system(size: 16, weight: .medium)).foregroundStyle(BackplaneDesign.dim)
                .frame(width: 22, height: 22).padding(.leading, indent).padding(.top, dense ? 4 : 8).accessibilityIdentifier("data.section.badge." + r.id)
        } else if !glyphName.isEmpty {
            Image(systemName: dGlyphSymbol(glyphName)).font(.system(size: 14, weight: .medium)).foregroundStyle(dGlyphColor(glyphTone))
                .frame(width: 18, height: 20).padding(.leading, indent).padding(.top, dense ? 4 : 8).accessibilityIdentifier("data.section.glyph." + r.id)
        }
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: dense ? 1 : 3) {
                Button { if !r.off { open(r.kind == "wait" && !r.page.isEmpty ? r.page : r.nav) } } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if r.unread && !hasLeadingMark { Circle().fill(BackplaneDesign.ok).frame(width: 6, height: 6) }
                        Text(r.title).dui(15, weight: (r.word == "needs" || r.unread) ? .semibold : .medium).foregroundStyle(BackplaneDesign.text).lineLimit(dense ? 1 : 2).multilineTextAlignment(.leading)
                        if r.pinned { Image(systemName: "pin.fill").font(.system(size: 9)).foregroundStyle(BackplaneDesign.faint).accessibilityIdentifier("data.section.pinned." + r.id) }
                        Spacer(minLength: 6)
                        if !dynamicTypeSize.isAccessibilitySize && !timeText.isEmpty {
                            Text(timeText).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1).fixedSize().dChromeCap()
                        }
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityIdentifier("data.section.thread." + r.id)
                let showProjLink = showProject && r.kind != "wait" && !r.project.isEmpty && onOpenProject != nil
                if displayPill != nil || showProjLink || !meta.isEmpty || (dynamicTypeSize.isAccessibilitySize && !timeText.isEmpty) {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        if let p = displayPill { DStatusPill(pill: p, dot: !hasLeadingMark).accessibilityIdentifier("data.section.pill." + r.id) }
                        if showProjLink, let onOpenProject {
                            if displayPill != nil { Text("·").dui(12).foregroundStyle(BackplaneDesign.faint) }
                            Button { onOpenProject() } label: {
                                Text(r.project).dui(12, weight: .medium).foregroundStyle(BackplaneDesign.accent).lineLimit(1).truncationMode(.tail)
                            }.buttonStyle(.plain).accessibilityIdentifier("data.section.projlink." + r.id)
                        }
                        if (displayPill != nil || showProjLink) && !meta.isEmpty { Text("·").dui(12).foregroundStyle(BackplaneDesign.faint) }
                        if !meta.isEmpty { Text(meta).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail) }
                        if dynamicTypeSize.isAccessibilitySize && !timeText.isEmpty {
                            Text("· " + timeText).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1).fixedSize()
                        }
                        Spacer(minLength: 4)
                    }.dChromeCap()
                }
                if showDetail {
                    Text(r.detail).dui(13).foregroundStyle(detailColor).lineLimit(dense ? 1 : 2).multilineTextAlignment(.leading)
                        .accessibilityIdentifier("data.section.detail." + r.id)
                }
                if r.kind == "wait" && !r.actions.isEmpty, let onAct {
                    FlowRow(spacing: 8) {
                        ForEach(Array(r.actions.enumerated()), id: \.element.id) { idx, a in
                            Button(streamed(Tr.t(a.label))) { onAct(a.action, a.value) }
                                .buttonStyle(DButton(primary: idx == 0))
                                .accessibilityIdentifier("data.section.waitact." + r.id + "." + a.label)
                        }
                    }.padding(.top, 6).padding(.bottom, 2).dChromeCap()
                }
                if !r.refs.isEmpty {
                    HStack(spacing: 8) {
                        ForEach(r.refs.prefix(3)) { ref in
                            if let u = URL(string: ref.url), !ref.url.isEmpty {
                                Button { openURL(u) } label: {
                                    Text(ref.label).dmono(11, bold: true).foregroundStyle(BackplaneDesign.accent).lineLimit(1)
                                }.buttonStyle(.plain)
                            } else if !ref.label.isEmpty {
                                Text(ref.label).dmono(11, bold: true).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                            }
                        }
                        Spacer(minLength: 0)
                    }.dChromeCap()
                }
                if !r.next.isEmpty {
                    HStack(alignment: .firstTextBaseline, spacing: 4) {
                        Text(Tr.t("Next") + ":").dmono(11, bold: true).foregroundStyle(BackplaneDesign.warn)
                        Text(r.next).dui(12, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(2).multilineTextAlignment(.leading)
                    }.accessibilityIdentifier("data.section.next." + r.id)
                }
            }.padding(.leading, hasLeadingMark ? 0 : indent).padding(.trailing, 12).padding(.vertical, dense ? 4 : 7).frame(minHeight: 44).contentShape(Rectangle()).opacity(r.off || faded ? 0.55 : 1)
            .onTapGesture { if !r.off { open(r.kind == "wait" && !r.page.isEmpty ? r.page : r.nav) } }
        }
        }.accessibilityHint(r.tip)
    }
}

/// Compact single-line Waiting project row: icon · name · waitTag · waitWhen. Tap opens project; trailing swipe resumes.
struct DataWaitingProjectRow: View {
    let r: DSecRow
    var body: some View {
        HStack(spacing: 8) {
            if r.icon == "backplane" { BrandMark(size: 14) }
            else { Image(systemName: dataBadgeSymbol(r.icon)).font(.system(size: 14)).foregroundStyle(Color(css: r.css) ?? BackplaneDesign.ok).frame(width: 20) }
            Text(r.title).dui(14, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(1)
            Spacer(minLength: 4)
            if !r.waitTag.isEmpty || !r.waitWhen.isEmpty {
                let waitText = [r.waitTag, r.waitWhen].filter { !$0.isEmpty }.map { Tr.t($0) }.joined(separator: " · ")
                Text(waitText).dui(12, weight: .medium).foregroundStyle(r.waitOver ? BackplaneDesign.bad : BackplaneDesign.warn).lineLimit(1).fixedSize()
            }
        }.padding(.leading, 14).padding(.trailing, 12).frame(minHeight: 44).contentShape(Rectangle()).opacity(r.off ? 0.55 : 1)
    }
}

/// An agenda row (Reminders & tasks section): reminder or open task-board item with schedule, status, and optional jump target.
struct DataAgendaRow: View {
    let r: DSecRow; let open: (String) -> Void
    private var isReminder: Bool { r.kind == "reminder" }
    private var meta: String {
        [r.status, r.project].filter { !$0.isEmpty }.joined(separator: " · ")
    }
    var body: some View {
        Button { if !r.nav.isEmpty { open(r.nav) } } label: {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: isReminder ? "bell.fill" : "checklist")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(isReminder ? BackplaneDesign.warn : BackplaneDesign.accent)
                    .frame(width: 18, height: 20, alignment: .center)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(r.title).dui(14, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(2).multilineTextAlignment(.leading)
                        Spacer(minLength: 6)
                        if !r.when.isEmpty {
                            Text(r.when).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).fixedSize().dChromeCap()
                        }
                    }
                    if !meta.isEmpty {
                        Text(meta).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.middle).dChromeCap()
                    }
                }
            }
            .padding(.leading, 14).padding(.trailing, 12).padding(.vertical, 8).frame(minHeight: 44).contentShape(Rectangle())
        }.buttonStyle(.plain).disabled(r.nav.isEmpty).accessibilityIdentifier("data.section.agenda." + r.id)
    }
}
/// A swarm row that wants the person (its `need`): the row, the need's line, and one small button per action under it. A press on the row or on
/// "board" opens the swarm's page; "open" the member's thread; the others call `swarm.act` (Swarm.press), and its reply may open an account's
/// sign-in or a thread. A refusal shows the hub's words under the buttons. `after` runs once the hub has answered (a project page reads its lists again).
struct DataSwarmNeedRow: View {
    let client: DataClient; let r: DSecRow; let need: DSwarmNeed; let room: String
    let openRoom: () -> Void; let openThread: (String) -> Void; var after: () async -> Void = {}
    @State private var busy = false
    @State private var error = ""
    /// under the row's title: past its badge (14 + 22 + 10) or its glyph (14 + 18 + 10), as DataSectionThread draws them
    private var inset: CGFloat { !r.icon.isEmpty || !r.css.isEmpty ? 46 : !r.glyph.isEmpty || !r.wake.isEmpty || r.kind == "wait" ? 42 : 14 }
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            DataSectionThread(r: r) { _ in openRoom() }
            Text(Tr.t(need.line)).dui(13).foregroundStyle(BackplaneDesign.bad).lineLimit(3).fixedSize(horizontal: false, vertical: true)
                .padding(.leading, inset).padding(.trailing, 12).accessibilityIdentifier("data.section.need." + r.id)
            FlowRow(spacing: 8) {
                ForEach(Swarm.buttons(need, rowRoom: room)) { a in
                    Button(streamed(Tr.t(a.label))) { press(a) }.buttonStyle(DButton()).disabled(busy)
                        .accessibilityIdentifier("data.section.need." + a.act + "." + r.id)
                }
            }.padding(.leading, inset).padding(.trailing, 12).padding(.top, 6).padding(.bottom, error.isEmpty ? 8 : 4)
            if !error.isEmpty { Text(error).dmono(11).foregroundStyle(BackplaneDesign.bad).lineLimit(2).padding(.leading, inset).padding(.trailing, 12).padding(.bottom, 8).accessibilityIdentifier("data.section.need.error." + r.id) }
        }
    }
    private func press(_ a: DSwarmNeedAct) {
        switch Swarm.press(a, rowRoom: room) {
        case .board?: openRoom()
        case .thread(let t)?: openThread(t)
        case .request(let p)?:
            busy = true; error = ""
            Task {
                do {
                    switch try await client.swarmNeedAct(p) {
                    case .account(let id)?: client.pushAccount = id
                    case .thread(let t)?: openThread(t)
                    case nil: break
                    }
                } catch { self.error = error.localizedDescription }
                busy = false; await after()
            }
        case nil: break
        }
    }
}
/// New folder… pressed in a row's menu: the item, and what to read again once the hub made the folder.
struct DFolderAsk { let item: DMenuItem; let after: () async -> Void }
/// Asks its name, once for the whole app: the row that was pressed may move or leave the list meanwhile.
struct DFolderAskAlert: ViewModifier {
    @Bindable var client: DataClient
    func body(content: Content) -> some View {
        content.alert(Tr.t("New folder"), isPresented: Binding(get: { client.folderAsk != nil }, set: { if !$0 { client.folderAsk = nil } }), presenting: client.folderAsk) { ask in
            TextField(Tr.t("Title"), text: $client.folderName)
            Button(Tr.t("Create")) { if let v = ask.item.folderNamed(client.folderName) { Task { await client.rowAct(DMenuItem.folderNew, v); await ask.after() } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
    }
}
extension DataClient {
    func askFolder(_ m: DMenuItem, after: @escaping () async -> Void = {}) { folderName = ""; folderAsk = DFolderAsk(item: m, after: after) }
    /// An item of a thread menu's list (a project, a machine, a folder, New folder…), or Remove from folder.
    func pick(_ m: DMenuItem, after: @escaping () async -> Void) {
        if m.isNewFolder { askFolder(m, after: after); return }
        Task {
            await rowAct(m.action.isEmpty ? DMenuItem.moveProject : m.action, m.value)
            await after()
        }
    }
}
/// What a long press on a thread row offers (farHide), for a row that puts an item of its own before it.
struct DSectionThreadMenu: View {
    let r: DSecRow
    let client: DataClient
    var after: () async -> Void = {}
    var body: some View {
        if !r.hide.isEmpty { Button(Tr.t("Hide"), systemImage: "eye.slash") { Task { await client.rowAct("thread-hide", r.hide) } } }
        if !r.isProject && r.swarmRoom == nil { ForEach(DMenuItem.thread(r.menu)) { m in
            // a chat in no project: Move to project… lists the hub's projects (`sub`, each a `row-move-project`), Move to folder… the project's folders; Remove from folder is a
            // `sidebar.act` too, every other item a thread.act
            if m.isMove { Menu { ForEach(m.sub.indices, id: \.self) { i in Button(streamed(m.sub[i].isNewFolder ? Tr.t(m.sub[i].label) : m.sub[i].label)) { client.pick(m.sub[i], after: after) }.accessibilityIdentifier("data.section." + m.id + "." + r.id + ".\(i)") } } label: { Label(streamed(Tr.t(m.label)), systemImage: m.id == "move_machine" ? "desktopcomputer" : "folder") }.accessibilityIdentifier("data.section." + m.id + "." + r.id) }
            else if m.isUnfile { Button(streamed(Tr.t(m.label))) { client.pick(m, after: after) }.accessibilityIdentifier("data.section." + m.id + "." + r.id) }
            else { Button(streamed(Tr.t(m.label))) { Task { await client.sectionThreadAct(r.id, m.id); await after() } }.accessibilityIdentifier("data.section." + m.id + "." + r.id) }
        } }
        // what a swipe does, for a finger that would rather press: the spans it can be snoozed for, or Wake
        if !r.snooze.isEmpty { Menu { ForEach(r.snooze) { o in Button(streamed(Tr.t(o.label))) { Task { await client.snoozeRow(o.value); await after() } } } } label: { Label(Tr.t("Snooze"), systemImage: "clock") } }
        if !r.wake.isEmpty { Button(Tr.t("Wake"), systemImage: "bell") { Task { await client.snoozeRow(r.wake); await after() } } }
    }
}
extension View {
    /// A long press on a thread row. Another machine's thread (the hub's `hide`): Hide, here only, until something new happens there (`thread-hide`).
    /// A thread of this hub (the hub's `menu`): Pin or Unpin (a pinned thread stays under its project and never settles by itself), Settle or
    /// Unsettle, Archive. `after` runs once the hub has answered (a project page reads its lists again).
    func farHide(_ r: DSecRow, _ client: DataClient, after: @escaping () async -> Void = {}) -> some View {
        contextMenu {
            DSectionThreadMenu(r: r, client: client, after: after)
        }
    }
    /// A thread row's swipes (native, in a List): to the left Snooze, one button per span the hub offers (a full swipe takes the first, 1 hour), or
    /// Wake on a snoozed row; to the right Settle, on a row the hub lets one press settle. A row with neither has no swipe.
    func rowSwipes(_ r: DSecRow, _ client: DataClient, after: @escaping () async -> Void = {}) -> some View {
        swipeActions(edge: .trailing, allowsFullSwipe: true) {
            ForEach(r.snooze) { o in
                Button { Task { await client.snoozeRow(o.value); await after() } } label: { Label(streamed(Tr.t(o.label)), systemImage: "clock") }
                    .tint(o.id == r.snooze.first?.id ? BackplaneDesign.accent : BackplaneDesign.dim).accessibilityIdentifier("data.section.snooze." + r.id)
            }
            if !r.wake.isEmpty { Button { Task { await client.snoozeRow(r.wake); await after() } } label: { Label(Tr.t("Wake"), systemImage: "bell") }.tint(BackplaneDesign.accent).accessibilityIdentifier("data.section.wake." + r.id) }
        }
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            if !r.settle.isEmpty { Button { Task { await client.sectionThreadAct(r.id, "settle"); await after() } } label: { Label(Tr.t("Settle"), systemImage: "checkmark") }.tint(BackplaneDesign.ok).accessibilityIdentifier("data.section.settle." + r.id) }
        }
    }
}
/// A project row of a section: its badge and name, a PCB chip when it has a board, the machines' dots, what runs and what waits in it; a press
/// opens its page. `tall` is a row of the bench (Pinned, Recent): the ones a thumb goes for.
struct DataSectionProject: View {
    let r: DSecRow; var faded = false; var tall = false; var toggleFold: () -> Void = {}
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.duoDense) private var dense
    private var hasMeta: Bool { r.needsCount > 0 || r.running > 0 || r.dots.count > 1 || r.mark != nil }
    private func state(_ word: String, _ color: Color) -> some View {
        HStack(spacing: 4) {
            Circle().fill(color).frame(width: 6, height: 6)
            Text(word).dui(12, weight: .medium).foregroundStyle(color).lineLimit(1)
        }.fixedSize().accessibilityElement(children: .combine)
    }
    var body: some View {
        HStack(spacing: 8) {
            // the fold: a tap on the chevron folds its threads away or back (the hub keeps it); a tap elsewhere opens the page
            if r.canFold {
                Button(action: toggleFold) { Image(systemName: r.folded ? "chevron.right" : "chevron.down").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint).frame(width: 44, height: 44).contentShape(Rectangle()) }
                    .buttonStyle(.plain).accessibilityLabel(streamed(Tr.t(r.folded ? "Show" : "Hide"))).accessibilityIdentifier("data.section.fold." + r.key).padding(.leading, -8).padding(.trailing, -14)
            } else { Color.clear.frame(width: 6, height: 44) }
            if r.icon == "backplane" { BrandMark(size: tall ? 16 : 14) } else { Image(systemName: dataBadgeSymbol(r.icon)).font(.system(size: tall ? 16 : 14)).foregroundStyle(Color(css: r.css) ?? BackplaneDesign.ok).frame(width: 20) }
            // the name has the width to itself and wraps; what is known of it goes under, so a long name and a busy project never squeeze each other
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(r.title).dui(15, weight: tall ? .semibold : .medium).foregroundStyle(BackplaneDesign.text).lineLimit(size.isAccessibilitySize ? 4 : 2).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    if r.pinned { Image(systemName: "pin.fill").font(.system(size: 9)).foregroundStyle(BackplaneDesign.faint) }
                }
                if hasMeta {
                    HStack(spacing: 8) {
                        if r.needsCount > 0 { state(Tr.t("Needs you"), BackplaneDesign.bad).accessibilityIdentifier("data.section.needs." + r.key) }
                        else if r.running > 0 { state(Tr.ios_sections_running(n: r.running), BackplaneDesign.accent) }
                        if r.dots.count > 1 { HStack(spacing: 3) { ForEach(Array(r.dots.enumerated()), id: \.offset) { _, d in Circle().fill(d.dim ? BackplaneDesign.faint : (d.here ? BackplaneDesign.accent : BackplaneDesign.dim)).frame(width: 5, height: 5) } }.accessibilityHidden(true) }
                        // the other machine it lives on, by the hub's mark (none when its threads below say it)
                        if let m = r.mark { Text(dAway(m.short, m.away)).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1).truncationMode(.tail).accessibilityIdentifier("data.section.machine." + r.key) }
                    }.dChromeCap()
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
            if !r.age.isEmpty { Text(r.age).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1).fixedSize().dChromeCap() }
            Image(systemName: "chevron.right").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint).accessibilityHidden(true)
        }.padding(.leading, 8).padding(.trailing, 12).padding(.vertical, dense ? 1 : 4).frame(minHeight: dense ? 44 : tall ? 52 : 48).contentShape(Rectangle()).opacity(faded || r.off ? 0.55 : 1)
    }
}

/// A project's page: running, then needs you, then recent, then Done (n) folded; every machine's threads.
/// A plain room under its project (its page has the same row): `#` and its name. It has no state of its own; its threads count on the project's row.
struct DataRoomRow: View {
    let room: DRoom; var indent: CGFloat = 14; let open: () -> Void
    var body: some View {
        Button(action: open) {
            HStack(spacing: 8) {
                Text(verbatim: "#").dmono(13).foregroundStyle(BackplaneDesign.dim).frame(width: 16)
                Text(streamed(room.name)).dui(14).foregroundStyle(BackplaneDesign.text).lineLimit(1); Spacer(minLength: 0)
                if let m = room.mark { Text(dAway(m.short, m.away)).dmono(11).foregroundStyle(BackplaneDesign.faint) }
            }.padding(.leading, indent).padding(.trailing, 12).frame(minHeight: 40).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("data.section.room." + room.id)
    }
}

struct DataProjectPageView: View {
    let client: DataClient; let route: DProjectRoute
    @Binding var path: NavigationPath
    var onNew: (String) -> Void = { _ in }   // New thread in this project (the New thread sheet: where it runs, and the machine picker)
    private var project: DProject? { client.projects.first { !$0.key.isEmpty && $0.key == route.key } }
    @State private var read = ProjectPageRead<DProjectPage>()
    private var page: DProjectPage? { read.page }
    @State private var done = false
    // Buy it beside New thread, as a thread's header has it: the hub's button for this project. A buy thread starts an agent's turn at once, so a
    // press asks first (`buyAsk`), and only its answer makes the buy thread and opens it
    @State private var buy: DBuy?
    @State private var buyAsk: DBuy?
    @State private var buying = false
    @State private var buyFailed = ""
    /// a long Done list: its newest rows, the rest behind the hub's "Older (m)" (`page-older`)
    @State private var older = false
    /// what the project is, as the desktop's project page opens: its goal (a tap shows it whole) and its boards
    @State private var card: DProjectCard?
    @State private var whole = false
    @State private var readme: String?
    @State private var boards: [String] = []
    @State private var projectRail = ProjectRailState()
    @State private var ensuringTab = ""
    var body: some View {
        let hasProjectRail = client.has("rail") && client.has("rail.project")
        let hasGerbers = client.has("gerbers")
        List {
            // as the desktop's project page: the folder (selectable), and the viewer strip driven by `viewer.rail {project, prefer}`
            // (falling back to Board/Schematic/3D + Files on older hubs without `rail.project` or linked machines)
            if let p = project {
                let railStrip = projectRail.strip(hasRail: hasProjectRail, gerbersSupported: hasGerbers, hasBoards: !(card?.boards.isEmpty ?? true))
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                    if !p.root.isEmpty { Text(verbatim: streamed(p.root)).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(2).textSelection(.enabled).dChromeCap().accessibilityIdentifier("data.project.page.path") }
                    Spacer()
                    if !p.gone { EditorMenu(client: client, thread: "project-home-" + p.id, path: "") }
                    }
                    // the folder is not there any more (the hub's `gone`): said under the path, as the desktop's page does
                    if p.gone { Text(Tr.k("android.project.gone")).dui(13).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("data.project.page.gone") }
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(Array(railStrip.enumerated()), id: \.element.id) { idx, item in
                                if idx > 0 && !item.group.isEmpty && !railStrip[idx - 1].group.isEmpty && item.group != railStrip[idx - 1].group {
                                    Rectangle()
                                        .fill(BackplaneDesign.line)
                                        .frame(width: 1, height: 18)
                                }
                                Button {
                                    guard ensuringTab.isEmpty, let target = projectRail.targetForTap(item) else { return }
                                    if target.needsEnsure {
                                        ensuringTab = target.tab
                                        Task {
                                            defer { ensuringTab = "" }
                                            if let ensured = await client.viewerRailProject(p.id, page: ViewerRail.idForTab(target.tab), diff: target.tab == "Diff", prefer: projectRail.host, ensure: true), projectRail.acceptsHost(ensured.host, for: p.id) {
                                                projectRail = projectRail.applyEnsuredHost(ensured.host)
                                                path.append(DViewerRoute(id: ensured.host, tab: target.tab))
                                            } else {
                                                client.say(Tr.k("android.hub.err.nothread"))
                                            }
                                        }
                                    } else {
                                        path.append(DViewerRoute(id: target.threadId, tab: target.tab))
                                    }
                                } label: {
                                    HStack(spacing: 5) {
                                        Text(Tr.t(item.label.isEmpty ? item.tab : item.label))
                                            .dui(13, weight: .semibold).lineLimit(1).fixedSize()
                                            .foregroundStyle(item.disabled ? BackplaneDesign.faint : BackplaneDesign.text)
                                        if let badge = item.badge {
                                            DViewerRailBadgeView(badge: badge)
                                        }
                                    }
                                    .padding(.horizontal, 14).frame(minHeight: 44)
                                    .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                                    .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
                                }
                                .buttonStyle(.plain)
                                .disabled(item.disabled || !ensuringTab.isEmpty)
                                .accessibilityIdentifier("data.project.page.tool.\(item.tab)")
                            }
                        }
                    }.dChromeCap()
                    // more than one board: each opens on its own, as the desktop's project page lists them (one board: Board above is it)
                    if boards.count > 1 {
                        ForEach(boards, id: \.self) { b in
                            Button { path.append(DViewerRoute(id: "project-home-" + p.id, file: b)) } label: {
                                HStack(spacing: 8) {
                                    Image(systemName: "cpu").font(.system(size: 13)).foregroundStyle(BackplaneDesign.dim)
                                    Text(verbatim: streamed(b)).dmono(12).foregroundStyle(BackplaneDesign.text).lineLimit(2).multilineTextAlignment(.leading)
                                    Spacer(minLength: 0)
                                    Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint)
                                }.frame(minHeight: 44).contentShape(Rectangle())
                            }.buttonStyle(.plain).accessibilityIdentifier("data.project.page.board")
                        }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 8).dataRow(BackplaneDesign.background)
            }
            if let c = card, !c.goal.isEmpty || !c.boards.isEmpty || c.leadDays > 0 || !c.estimateWarnings.isEmpty {
                Button { whole.toggle() } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        if !c.goal.isEmpty { Text(c.goal).dui(14).foregroundStyle(BackplaneDesign.text).lineLimit(whole ? 20 : 2).multilineTextAlignment(.leading) }
                        if !c.boards.isEmpty { Text(Tr.t("Boards").uppercased() + "  " + c.boards.joined(separator: " · ")).dmono(10).foregroundStyle(BackplaneDesign.dim).lineLimit(2).dChromeCap() }
                        if c.leadDays > 0 { Text(Tr.order_lead_days(days: c.leadDays)).dui(12).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("data.project.page.lead") }
                        if !c.estimateWarnings.isEmpty { Text(Tr.order_estimate_warnings(warnings: c.estimateWarnings)).dui(12).foregroundStyle(BackplaneDesign.warn).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("data.project.page.warnings") }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 8).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityIdentifier("data.project.page.card").dataRow(BackplaneDesign.background)
            }
            if !buyFailed.isEmpty { Text(buyFailed).dui(13).foregroundStyle(BackplaneDesign.bad).padding(.horizontal, 14).padding(.vertical, 6).dataRow(BackplaneDesign.background) }
            if read.failed {
                Button(Tr.k("tools.retry")) { Task { await load() } }.dataRow(BackplaneDesign.background)
            }
            if let page {
                if !page.rooms.isEmpty {
                    DHeading(text: Tr.t("Rooms")).padding(.leading, 12).padding(.top, 12).padding(.bottom, 4).dataRow(BackplaneDesign.background)
                    ForEach(page.rooms) { r in DataRoomRow(room: r) { path.append(r) }.dataRow(BackplaneDesign.background) }
                }
                ForEach(page.sections.filter { !$0.rows.isEmpty || ($0.fold && $0.count > 0) }) { s in
                    DataSectionHead(s: s) { if s.toggle == "page-older" { older = !s.open } else { done = !s.open }; Task { await load() } }.dataRow(BackplaneDesign.background)
                    ForEach(s.rows) { r in
                        if let room = r.swarmRoom, let n = r.need { DataSwarmNeedRow(client: client, r: r, need: n, room: room, openRoom: { path.append(DSwarmRoute(id: room, name: r.title)) }, openThread: { path.append($0) }) { await load() }.dataRow(BackplaneDesign.background) }
                        else { DataSectionThread(r: r) { nav in if let room = r.swarmRoom { path.append(DSwarmRoute(id: room, name: r.title)) } else { path.append(nav) } }.farHide(r, client) { await load() }.rowSwipes(r, client) { await load() }.dataRow(BackplaneDesign.background) }
                    }
                }
                if page.sections.allSatisfy({ $0.rows.isEmpty && $0.count == 0 }) { Text(Tr.t("No threads")).dui(14).foregroundStyle(BackplaneDesign.faint).padding(14).dataRow(BackplaneDesign.background) }
                // under the threads, as the desktop's project page: its README (when it has one) and its goal and notes, folded, read-only
                if let p = project {
                    if let r = readme { DataProjectNote(title: Tr.k("gpui.readme").uppercased(), tag: "readme", empty: "", project: p.id) { r }.dataRow(BackplaneDesign.background) }
                    if client.has("projecthome") { DataProjectNote(title: Tr.k("gpui.goal.notes"), tag: "goal", empty: Tr.k("gpui.no.goal.yet.ask.an"), project: p.id, online: client.conn == .online) { try await client.projectIntent(p.id) }.id(p.id).dataRow(BackplaneDesign.background) }
                }
            } else if !read.failed { DLoading(text: Tr.t("Loading…")).dataRow(BackplaneDesign.background) }
        }
        .listStyle(.plain).scrollContentBackground(.hidden).environment(\.defaultMinListRowHeight, 1)
        .background(BackplaneDesign.background)
        // opening the page is a visit: the hub's bench (Recent) follows where the person was last, on this phone too
        .dataBar(route.title).task { await client.visitProject(route.key); await load() }.refreshable { await load() }
        .toolbar {
            if let b = buy {
                ToolbarItem(placement: .topBarTrailing) {
                    Button { buyAsk = b } label: { Image(systemName: "cart").foregroundStyle(BackplaneDesign.dim) }.disabled(buying).accessibilityLabel(streamed(Tr.t(b.label))).accessibilityIdentifier("data.project.page.buy")
                }.dflat()
            }
            if let p = project {
                ToolbarItem(placement: .topBarTrailing) {
                    Button { onNew(p.id) } label: { Image(systemName: "plus").foregroundStyle(BackplaneDesign.dim) }.accessibilityIdentifier("data.project.page.new")
                }.dflat()
            }
        }
        .confirmationDialog(Tr.ios_buy_ask(project: route.title), isPresented: Binding(get: { buyAsk != nil }, set: { if !$0 { buyAsk = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Buy it")) { if let b = buyAsk { startBuy(b) } }.accessibilityIdentifier("data.project.page.buy.confirm")
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
        .task(id: "\(project?.id ?? "")|\(client.conn == .online)") { if client.conn == .online, let p = project { buy = await client.buyOfProject(p.id); card = await client.projectCard(p.id)
            readme = (await client.fileBytes("project-home-" + p.id, "README.md")).flatMap { String(data: $0, encoding: .utf8) }
            boards = await client.projectBoards(p.id) } }
        .task(id: "\(project?.id ?? "")|\(client.conn == .online)|\(hasProjectRail)|\(page?.sections.count ?? -1)") {
            guard let p = project else { return }
            let (nextState, req) = projectRail.beginRequest(projectId: p.id, hasRail: hasProjectRail)
            projectRail = nextState
            guard client.conn == .online, hasProjectRail, ViewerRail.canUseProjectRail(projectId: p.id) else { return }
            if let got = await client.viewerRailProject(p.id, prefer: req.prefer) {
                projectRail = projectRail.onReply(req, reply: got, hasRail: client.has("rail") && client.has("rail.project"))
            } else {
                projectRail = projectRail.onFailure(req, hasRail: client.has("rail") && client.has("rail.project"))
            }
        }
    }
    private func startBuy(_ b: DBuy) {
        guard !buying else { return }; buying = true; buyFailed = ""
        Task { do { let t = try await client.buy(b.thread); if !t.isEmpty { client.linkTarget = DLinkTarget(kind: .thread, id: t) } } catch { buyFailed = error.localizedDescription }; buying = false }
    }
    private func load() async {
        let request = read.begin()
        do {
            let reply = try await client.projectPage(route.key, done: done, older: older)
            read.finish(request, reply)
        } catch { read.fail(request) }
    }
}

/// A folded note of a project's page (README, Goal & notes): the head as a section's, the text in the app's Markdown when opened; `load` runs then.
struct DataProjectNote: View {
    let title: String
    let tag: String
    let empty: String
    var project = ""
    var online = true
    let load: () async throws -> String
    @State private var open = false
    @State private var result = ProjectNoteRead.loading
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button { open.toggle() } label: {
                HStack(spacing: 6) {
                    Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(BackplaneDesign.dim).frame(width: 12, alignment: .leading)
                    Text(verbatim: streamed(title)).dmono(11).foregroundStyle(BackplaneDesign.dim)
                    Spacer()
                }.frame(minHeight: 44).contentShape(Rectangle())
            }.buttonStyle(.plain).dChromeCap().accessibilityIdentifier("data.project.page.\(tag)")
            if open {
                switch result {
                case .ready(let t):
                    if t.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { Text(verbatim: streamed(empty)).dui(13).foregroundStyle(BackplaneDesign.faint) }
                    else { DataMarkdown(text: t, thread: project.isEmpty ? "" : "project-home-\(project)", project: project).accessibilityIdentifier("data.project.page.\(tag).text") }
                case .loading: Text(Tr.t("Loading…")).dui(13).foregroundStyle(BackplaneDesign.faint)
                case .failed(let problem): Text(Tr.t(problem)).dui(13).foregroundStyle(BackplaneDesign.bad)
                }
            }
        }.padding(.leading, 14).padding(.trailing, 12).padding(.vertical, 2)
        .task(id: [open, online]) {
            guard open, result.needsRead else { return }
            guard online else { result = .failed("Not connected to the hub."); return }
            result = .loading
            do {
                let value = try await load()
                if !Task.isCancelled { result = .ready(value) }
            } catch {
                if !Task.isCancelled { result = .failed(error.localizedDescription) }
            }
        }
    }
}
