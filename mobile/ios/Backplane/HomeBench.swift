import SwiftUI

// Home as a workbench: one card per project with its work inside, the bots over them, and what needs the person in a deck under the thumb, one request
// at a time. The hub decides what is listed and its order. This file only draws it; the screen that owns navigation and dialogs hands in the rest.

/// What home gets from the screen around it. Erased, so the compiler checks each part by itself.
struct BenchParts {
    /// Banners and notices at the head of the list.
    var top: AnyView
    /// Old chats with no project.
    var history: AnyView
    var newMenu: AnyView
    var projectMenu: (DSecRow) -> AnyView
    var newThread: () -> Void
    var newProject: () -> Void
    var renameGroup: (DSection) -> Void
    var newBot: () -> Void
    var deleteBot: (DBot) -> Void
    var deleteRoom: (DRoom) -> Void
    var openRoom: (DRoom) -> Void
}

/// One thing that waits on the person.
enum BenchAsk: Identifiable {
    case prompt(DSecondPrompt.Card), conflict(DMemoryConflict), row(DSecRow), bot(DBot), far(Overview.AskAt)
    var id: String {
        switch self {
        case .prompt(_): "second"
        case .conflict(let c): "conflict." + c.id
        case .row(let r): "row." + r.id
        case .bot(let b): "bot." + b.id
        case .far(let a): "far." + a.id
        }
    }
    /// In the order they are asked for: the hub's own, then the other paired hubs'.
    @MainActor static func all(_ client: DataClient, _ feed: HomeFeed, _ overview: Overview) -> [BenchAsk] {
        var out: [BenchAsk] = []
        if let card = client.secondPrompt?.card { out.append(.prompt(card)) }
        out += client.memoryCards.map(BenchAsk.conflict)
        out += feed.needs.map(BenchAsk.row)
        out += feed.waitingBots.map(BenchAsk.bot)
        out += overview.asks.filter { $0.hub != client.usingKey }.map(BenchAsk.far)
        return out
    }
}

// MARK: the screen

struct HomeBench: View {
    @Bindable var client: DataClient
    let bub: DBot?
    let selected: String
    /// Beside an open page: the page's half shows the requests, so the list has no deck.
    let beside: Bool
    /// The system's bar at the side of a folded Duo already holds Bub, search and New.
    let barAtSide: Bool
    let focusOn: Bool
    /// A pane someone asked for: focus, projects or crew. Emptied once it is shown.
    @Binding var jump: String
    let door: HomeDoor
    let parts: BenchParts
    @State private var center = SurfaceCenter.shared
    @State private var open = Set<String>()
    @State private var asksShown = false
    @State private var allRunning = false
    @State private var stopping: DSecRow?
    /// Beside a viewer on an unfolded Duo the list is 184 to 200 pt wide: symbols and counts there, no words in a bar.
    @State private var narrow = false

    private var away: [Overview.RowAt] { center.overview.working.filter { $0.hub != client.usingKey } }
    private var lists: [DSection] {
        client.sections.filter { Home.tab(section: $0.id, kind: $0.kind, tab: $0.tab) == .inbox && $0.id != "needs" && $0.id != "running" }
    }

    var body: some View {
        let feed = HomeFeed(client: client)
        let asks = BenchAsk.all(client, feed, center.overview)
        ScrollViewReader { proxy in
            List {
                head(feed, asks: asks.count)
                // what runs comes before what is done: with the requests it is what the person opens the app for
                running(feed)
                replies
                ForEach(feed.projects) { s in
                    BenchProjects(client: client, section: s, needs: feed.needs, selected: selected, door: door, parts: parts, stop: { stopping = $0 })
                }
                Section {
                    Button(action: parts.newProject) { Label(Tr.t("New project…"), systemImage: "folder.badge.plus").font(Kit.TypeRole.detail).foregroundStyle(Kit.accent).frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading).contentShape(Rectangle()) }
                        .buttonStyle(.plain).kitListRow().accessibilityIdentifier("home.bench.project.new")
                }
                otherLists
                parts.history
            }
            .kitList()
            .listSectionSpacing(Kit.Space.medium)
            .environment(\.defaultMinListRowHeight, Kit.touch)
            .contentMargins(.top, Kit.Space.small, for: .scrollContent)
            .refreshable { await client.refresh() }
            .accessibilityIdentifier("home.bench")
            .onChange(of: jump, initial: true) { _, to in
                guard !to.isEmpty else { return }
                jump = ""
                if to == "focus", !asks.isEmpty, !beside { asksShown = true; return }
                withAnimation(UIAccessibility.isReduceMotionEnabled ? nil : Kit.Motion.move) {
                    // (its head stays in view over the first project)
                    if to == "projects", let first = feed.projects.first(where: { !$0.rows.isEmpty })?.rows.first { proxy.scrollTo(first.id, anchor: UnitPoint(x: 0, y: 0.12)) }
                    else { proxy.scrollTo("bench.top", anchor: .top) }
                }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { foot(asks) }
        .onGeometryChange(for: Bool.self) { $0.size.width < 280 } action: { narrow = $0 }
        .sheet(isPresented: $asksShown) { BenchAsksPage(client: client, door: door) }
        .confirmationDialog(Tr.surface_car_stop_ask(title: center.overview.streamer ? Tr.k("surface.hidden.thread") : streamed(stopping?.title ?? "")), isPresented: Binding(get: { stopping != nil }, set: { if !$0 { stopping = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Stop"), role: .destructive) { if let r = stopping { Task { await center.stop(client.usingKey, thread: r.id) } } }
            Button(Tr.k("surface.stop.keep"), role: .cancel) {}
        }
    }

    @ViewBuilder private func head(_ feed: HomeFeed, asks: Int) -> some View {
        Section {
            BenchCrew(client: client, feed: feed, bub: bub, door: door, parts: parts)
                .listRowInsets(EdgeInsets()).listRowBackground(Color.clear).listRowSeparator(.hidden).id("bench.top")
            parts.top
            if focusOn { DataFocusHomeEntry(client: client, onOpen: door.focus).kitListRow() }
            if asks == 0 && feed.running.isEmpty && away.isEmpty && client.listsLoaded {
                Label(Tr.t("All clear"), systemImage: "checkmark.circle.fill").font(Kit.TypeRole.detail).foregroundStyle(Kit.good)
                    .frame(minHeight: Kit.touch).kitListRow().accessibilityIdentifier("data.inbox.clear")
            }
        }
    }

    /// Finished work not looked at yet. The rest of Recent is with the other lists.
    @ViewBuilder private var replies: some View {
        let rows = lists.first { $0.id == "recent" }?.rows.filter(\.unread) ?? []
        if !rows.isEmpty {
            Section {
                ForEach(rows.prefix(4)) { thread($0, place: true) }
            } header: { KitSectionHeader(title: Tr.t("Unread"), count: rows.count) }
        }
    }

    private func here(_ feed: HomeFeed) -> [DSecRow] {
        #if DEBUG
        // for a picture of the other computers' rows, which are the last of the list
        if ProcessInfo.processInfo.environment["BACKPLANE_HOME_RUNNING"] == "away" { return [] }
        #endif
        return feed.running
    }
    /// Everything at work, on this computer and the others. Three rows, then the rest on a press; a project's card has its own as well.
    @ViewBuilder private func running(_ feed: HomeFeed) -> some View {
        let all = here(feed), away = away, count = all.count + away.count, few = 3
        if count > 0 {
            Section {
                ForEach(allRunning ? all : Array(all.prefix(few))) { r in
                    BenchThread(client: client, r: r, place: true, selected: selected, door: door, stop: { stopping = $0 }, told: true)
                }
                ForEach(allRunning ? away : Array(away.prefix(max(0, few - all.count)))) { BenchAway(client: client, a: $0).kitListRow() }
                if !allRunning && count > few {
                    Button(Tr.gpui_mgmt_checks_more(n: count - few)) { withAnimation(UIAccessibility.isReduceMotionEnabled ? nil : Kit.Motion.move) { allRunning = true } }
                        .buttonStyle(.kitPlain).kitListRow().accessibilityIdentifier("home.running.more")
                }
            } header: { KitSectionHeader(title: Tr.t("Running"), count: count) }
        }
    }

    /// Recent, reminders, waiting, snoozed, chats, idle and the rooms: a line each, opened in place.
    @ViewBuilder private var otherLists: some View {
        let rooms = DRoom.crew(client.rooms)
        Section {
            ForEach(lists) { s in
                if s.kind == "note" {
                    DataNoteSection(s: s, onHeadAct: act).kitListRow()
                } else {
                    let shown = s.fold ? s.open : open.contains(s.id)
                    BenchFold(title: SidebarText.section(s.title, id: s.id), count: s.count, open: shown) {
                        if s.fold { client.toggleSection(s.toggle) } else { flip(s.id) }
                    }.accessibilityIdentifier("data.section." + s.id)
                    if shown { rows(of: s) }
                }
            }
            if !rooms.isEmpty {
                BenchFold(title: Tr.t("Rooms"), count: rooms.count, open: open.contains("rooms")) { flip("rooms") }.accessibilityIdentifier("home.bench.rooms")
                if open.contains("rooms") { ForEach(rooms) { BenchRoom(room: $0, selected: selected, parts: parts) } }
            }
        }
    }
    @ViewBuilder private func rows(of s: DSection) -> some View {
        if let a = s.headAction, !a.label.isEmpty {
            Button(streamed(Tr.t(a.label))) { act(a) }.buttonStyle(.kitPlain).kitListRow().accessibilityIdentifier("data.section.headact." + s.id)
        }
        ForEach(s.rows) { r in
            let project = s.kind == "waiting" && (r.kind == "project" || !r.key.isEmpty)
            BenchThread(client: client, r: r, place: true, selected: selected, door: door, stop: { stopping = $0 }, projectMenu: project ? parts.projectMenu : nil)
        }
        if s.more > 0 && !s.toggle.isEmpty {
            Button(Tr.gpui_mgmt_checks_more(n: s.more)) { client.toggleSection(s.toggle) }.buttonStyle(.kitPlain).kitListRow()
        }
    }
    private func flip(_ id: String) { if open.remove(id) == nil { open.insert(id) } }
    private func act(_ a: DSecAction) { Task { await client.rowAct(a.action, a.value) } }
    private func thread(_ r: DSecRow, place: Bool) -> some View {
        BenchThread(client: client, r: r, place: place, selected: selected, door: door, stop: { stopping = $0 })
    }

    // MARK: under the thumb

    @ViewBuilder private func foot(_ asks: [BenchAsk]) -> some View {
        VStack(spacing: Kit.Space.small) {
            if !asks.isEmpty && !beside { BenchDeck(client: client, asks: asks, narrow: narrow, door: door) { asksShown = true } }
            if !barAtSide { bar(quietNew: !asks.isEmpty && !beside) }
        }
        .padding(.horizontal, narrow ? Kit.Space.small : Kit.Space.gutter).padding(.vertical, Kit.Space.small)
        .background { LinearGradient(colors: [Kit.ground.opacity(0), Kit.ground], startPoint: .top, endPoint: .center).ignoresSafeArea(edges: .bottom) }
    }
    /// Search and New. New is the filled button, unless a request over it has one.
    private func bar(quietNew: Bool) -> some View {
        HStack(spacing: Kit.Space.small) {
            if client.has("search") {
                Button(action: door.search) {
                    Group {
                        if narrow { Image(systemName: "magnifyingglass").frame(maxWidth: .infinity, minHeight: 50) }
                        else { Label(Tr.t("Search"), systemImage: "magnifyingglass").lineLimit(1).padding(.horizontal, Kit.Space.gutter).frame(maxWidth: .infinity, minHeight: 50, alignment: .leading) }
                    }
                        .font(Kit.TypeRole.row).foregroundStyle(Kit.secondary)
                        .contentShape(Capsule()).kitFloating(in: Capsule())
                }.accessibilityLabel(Tr.t("Search")).accessibilityIdentifier("data.home.search")
            } else { Spacer(minLength: 0) }
            // a press starts a thread; held, it offers the rest
            Menu { parts.newMenu } label: { BenchNew(quiet: quietNew) } primaryAction: { parts.newThread() }
                .accessibilityLabel(Tr.t("New")).accessibilityIdentifier("data.new")
        }
        .buttonStyle(.plain).dynamicTypeSize(...DynamicTypeSize.accessibility1)
    }
}

private struct BenchNew: View {
    let quiet: Bool
    var body: some View {
        let plus = Image(systemName: "plus").font(.title3.weight(.semibold)).frame(minWidth: 50, minHeight: 50).contentShape(Circle())
        if quiet { plus.foregroundStyle(Kit.accent).kitFloating(in: Circle()) }
        else { plus.foregroundStyle(Kit.onAccent).background(Kit.accentFill, in: Circle()) }
    }
}

// MARK: the crew

/// Every bot with its cat, its name and how it is, in one line that scrolls sideways. Cats stand for bots and for nothing else.
private struct BenchCrew: View {
    let client: DataClient
    let feed: HomeFeed
    let bub: DBot?
    let door: HomeDoor
    let parts: BenchParts
    @ScaledMetric(relativeTo: .footnote) private var width: CGFloat = 76

    private var bots: [DBot] {
        let all = client.bots.filter { !$0.thread.isEmpty }
        return all.filter(\.uber) + all.filter { !$0.uber }
    }
    var body: some View {
        let needs = Set(feed.needs.map(\.id))
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(alignment: .top, spacing: Kit.Space.small) {
                ForEach(bots) { b in bot(b, needs) }
                Button(action: parts.newBot) {
                    VStack(spacing: Kit.Space.tight) {
                        Image(systemName: "plus").font(.body.weight(.medium)).foregroundStyle(Kit.accent).frame(width: 48, height: 48).background(Kit.card, in: Circle())
                        Text(Tr.t("New bot")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(2).multilineTextAlignment(.center)
                    }.frame(width: width).contentShape(Rectangle())
                }.accessibilityIdentifier("data.crew.switch.new")
            }
            .buttonStyle(.plain).dynamicTypeSize(...DynamicTypeSize.accessibility2)
        }
        .contentMargins(.trailing, Kit.Space.section, for: .scrollContent)
        // the row ends at the cards' edge: what goes on past it fades there
        .mask { HStack(spacing: 0) { Color.black; LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: Kit.Space.section) } }
    }
    private func bot(_ b: DBot, _ needs: Set<String>) -> some View {
        let t = feed.threadsByID[b.thread]
        let asks = Home.botNeedsAttention(threadId: b.thread, threadState: t?.state, waiting: t?.waiting ?? 0, threadStatus: t?.status ?? "", needsRowIds: needs)
        let s = Home.botStatus(note: b.note, threadId: b.thread, threadState: t?.state, waiting: t?.waiting ?? 0, threadStatus: t?.status ?? "", needsRowIds: needs, uber: b.uber)
        return Button { door.thread(b.thread) } label: {
            VStack(spacing: Kit.Space.tight) {
                Group {
                    if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: 42, bouncing: asks) }
                    else { Image(systemName: "at").font(.title3).foregroundStyle(Kit.accent) }
                }.frame(width: 48, height: 48)
                Text(verbatim: streamed(b.name)).font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(Kit.ink).lineLimit(2)
                Text(Tr.t(s.word)).font(.caption).foregroundStyle(s.tone == "bad" ? Kit.bad : s.tone == "run" ? Kit.accent : Kit.tertiary).lineLimit(2)
            }
            .multilineTextAlignment(.center).frame(width: width).contentShape(Rectangle())
        }
        .accessibilityElement(children: .ignore).accessibilityLabel(streamed(b.name))
        .accessibilityValue([Tr.t(s.word), b.mark.map { dAway($0.short, $0.away) } ?? ""].filter { !$0.isEmpty }.joined(separator: ", "))
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier(b.uber ? "data.home.bub" : "data.bot." + b.id)
        .contextMenu { if b.delete { Button(Tr.t("Delete bot"), systemImage: "trash", role: .destructive) { parts.deleteBot(b) } } }
    }
}

// MARK: projects

/// A section of projects as the hub sends it (pinned, active, a group, quiet). One with work in it is a card of its own; the others share one.
private struct BenchProjects: View {
    let client: DataClient
    let section: DSection
    let needs: [DSecRow]
    let selected: String
    let door: HomeDoor
    let parts: BenchParts
    let stop: (DSecRow) -> Void

    /// Neighbours with nothing under them stand together; the order stays the hub's.
    private var cards: [[DSecRow]] {
        var out: [[DSecRow]] = []
        for r in section.rows {
            if !busy(r), let last = out.last?.first, !busy(last) { out[out.count - 1].append(r) } else { out.append([r]) }
        }
        return out
    }
    private func busy(_ r: DSecRow) -> Bool { !r.folded && (!r.threads.isEmpty || !r.shownRooms.isEmpty || !r.shownFolders.isEmpty || r.doneCount > 0 || !swarms(r).isEmpty) }
    private func swarms(_ r: DSecRow) -> [DSwarmRow] {
        guard client.has("swarm"), !r.folded else { return [] }
        return Swarm.listed(client.swarms, project: r.id).filter { x in !needs.contains { $0.swarmRoom == x.id } }
    }
    var body: some View {
        let cards = cards
        // a section folded away has no rows: it keeps its name and its chevron
        if cards.isEmpty { Section { EmptyView() } header: { head } }
        ForEach(cards, id: \.first?.id) { rows in
            Section {
                ForEach(rows) { BenchProject(client: client, r: $0, swarms: swarms($0), selected: selected, door: door, parts: parts, stop: stop) }
            } header: { if rows.first?.id == cards.first?.first?.id { head } }
        }
        if section.more > 0 && !section.toggle.isEmpty && !section.fold {
            Button(Tr.gpui_mgmt_checks_more(n: section.more)) { client.toggleSection(section.toggle) }.buttonStyle(.kitPlain).kitListRow()
        }
    }
    private var head: some View {
        let title = SidebarText.section(section.title, id: section.id)
        return KitSectionHeader(title: title, count: section.fold ? section.count : nil) {
            HStack(spacing: Kit.Space.small) {
                if let a = section.headAction, !a.label.isEmpty { Button(streamed(Tr.t(a.label))) { Task { await client.rowAct(a.action, a.value) } }.buttonStyle(.kitPlain).accessibilityIdentifier("data.section.headact." + section.id) }
                if section.fold {
                    KitIconButton(symbol: section.open ? "chevron.down" : "chevron.right", label: Tr.t(section.open ? "Hide" : "Show") + " " + title, tint: Kit.secondary) { client.toggleSection(section.toggle) }
                }
            }
        }
        .contentShape(Rectangle()).accessibilityElement(children: .contain).accessibilityIdentifier("data.section." + section.id)
        .contextMenu { if section.rename { Button(Tr.t("Rename group"), systemImage: "pencil") { parts.renameGroup(section) } } }
    }
}

private struct BenchProject: View {
    let client: DataClient
    let r: DSecRow
    let swarms: [DSwarmRow]
    let selected: String
    let door: HomeDoor
    let parts: BenchParts
    let stop: (DSecRow) -> Void

    var body: some View {
        header
        ForEach(swarms) { x in
            BenchRow(title: x.name, status: x.state == "paused" ? .waiting : .running, word: Tr.t(x.state == "paused" ? "Paused" : "Working"), detail: x.spans, trailing: "\(x.members)", symbol: "circle.hexagongrid") { door.swarm(x.id, x.name) }
                .kitListRow(selected: x.id == selected).accessibilityIdentifier("data.swarm.row." + x.id)
        }
        ForEach(r.shownRooms) { BenchRoom(room: $0, selected: selected, parts: parts) }
        ForEach(r.threads) { thread($0) }
        ForEach(r.shownFolders) { f in
            BenchFold(title: streamed(f.title), count: f.count, symbol: "folder", open: f.open) { Task { await client.rowAct("folder-fold", f.id) } }.accessibilityIdentifier("data.section.folder." + f.id)
            ForEach(f.threads) { thread($0) }
        }
        if !r.folded && (r.doneCount > 0 || r.doneOpen) && !r.doneToggle.isEmpty {
            BenchFold(title: Tr.gpui_sections_done(n: r.doneCount), count: nil, open: r.doneOpen) { client.toggleSection(r.doneToggle) }.accessibilityIdentifier("data.section.done." + r.key)
            if r.doneOpen { ForEach(r.done) { thread($0) } }
        }
    }
    private func thread(_ t: DSecRow) -> some View { BenchThread(client: client, r: t, place: false, selected: selected, door: door, stop: stop) }

    private var state: (KitStatus, String)? {
        if r.needsCount > 0 { return (.needs, Tr.t("Needs you")) }
        return r.running > 0 ? (.running, Tr.ios_sections_running(n: r.running)) : nil
    }
    private var header: some View {
        HStack(spacing: Kit.Space.tight) {
            Button { door.project(r.key, r.title) } label: {
                HStack(spacing: Kit.Space.medium) {
                    Group {
                        if r.icon == "backplane" { BrandMark(size: 20) }
                        else { Image(systemName: dataBadgeSymbol(r.icon)).font(.body.weight(.medium)).foregroundStyle(Color(css: r.css) ?? Kit.good) }
                    }.frame(minWidth: 24).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: Kit.Space.hair) {
                        HStack(alignment: .firstTextBaseline, spacing: Kit.Space.tight) {
                            Text(verbatim: streamed(r.title)).font(Kit.TypeRole.section).foregroundStyle(Kit.ink).multilineTextAlignment(.leading)
                            if r.pinned { Image(systemName: "pin.fill").font(.caption2).foregroundStyle(Kit.tertiary).accessibilityLabel(Tr.t("Pinned")) }
                        }
                        if state != nil || r.mark != nil || !r.age.isEmpty {
                            HStack(spacing: Kit.Space.small) {
                                if let state { KitStatusLabel(status: state.0, word: state.1) }
                                Text(verbatim: [r.mark.map { dAway($0.short, $0.away) } ?? "", r.age].filter { !$0.isEmpty }.joined(separator: " · ")).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary)
                            }
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.vertical, Kit.Space.small).frame(minHeight: 48).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("data.section.project." + r.key)
            if r.canFold {
                KitIconButton(symbol: r.folded ? "chevron.right" : "chevron.down", label: Tr.t(r.folded ? "Show" : "Hide") + " " + streamed(r.title), tint: Kit.tertiary) { Task { await client.rowAct(r.fold, r.key) } }
                    .accessibilityIdentifier("data.section.fold." + r.key)
            }
        }
        .opacity(r.off ? 0.6 : 1)
        .kitListRow(selected: !selected.isEmpty && selected == "@project:" + r.key)
        .contextMenu { parts.projectMenu(r) }
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            if r.settleReady && !r.settle.isEmpty {
                Button { Task { await client.rowAct(r.settleAction.isEmpty ? "project-archive" : r.settleAction, r.settle) } } label: { Label(Tr.t("Make quiet"), systemImage: "checkmark") }.tint(Kit.good)
            }
        }
    }
}

// MARK: rows

/// A line that opens the rows under it.
private struct BenchFold: View {
    let title: String
    let count: Int?
    var symbol = ""
    let open: Bool
    let toggle: () -> Void
    var body: some View {
        Button(action: toggle) {
            HStack(spacing: Kit.Space.small) {
                if !symbol.isEmpty { Image(systemName: symbol).foregroundStyle(Kit.secondary).accessibilityHidden(true) }
                Text(verbatim: title).foregroundStyle(Kit.secondary).multilineTextAlignment(.leading)
                Spacer(minLength: Kit.Space.small)
                if let count { Text(verbatim: "\(count)").monospacedDigit().foregroundStyle(Kit.tertiary) }
                Image(systemName: open ? "chevron.down" : "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true)
            }
            .font(Kit.TypeRole.detail).frame(minHeight: Kit.touch).contentShape(Rectangle())
        }
        .buttonStyle(.plain).kitListRow().accessibilityHint(Tr.t(open ? "Hide" : "Show"))
    }
}

private struct BenchRoom: View {
    let room: DRoom
    let selected: String
    let parts: BenchParts
    var body: some View {
        BenchRow(title: room.name, status: .idle, word: "", detail: room.mark.map { dAway($0.short, $0.away) } ?? "", trailing: "", symbol: "number") { parts.openRoom(room) }
            .kitListRow(selected: room.id == selected).accessibilityIdentifier("data.room." + room.id)
            .contextMenu { if room.delete { Button(Tr.t("Delete room"), systemImage: "trash", role: .destructive) { parts.deleteRoom(room) } } }
    }
}

/// A thread, swarm, reminder or waiting project from the hub's lists, with its swipes and its long press.
private struct BenchThread: View {
    let client: DataClient
    let r: DSecRow
    /// Say which project it is in: not inside that project's own card.
    let place: Bool
    let selected: String
    let door: HomeDoor
    let stop: (DSecRow) -> Void
    /// Set for a project that waits: it has the project's long press, and its swipe resumes the project. A thread's would wake a thread.
    var projectMenu: ((DSecRow) -> AnyView)? = nil
    /// The list's head already says "Running": the line has room for the project and what it does.
    var told = false
    @Environment(\.openURL) private var openURL

    private var snoozed: Bool { !r.wake.isEmpty && r.key.isEmpty }
    private var status: KitStatus { snoozed || r.kind == "wait" || projectMenu != nil ? .waiting : r.pill.map { KitStatus(tone: $0.tone, failed: $0.label == "Failed") } ?? .idle }
    private var word: String {
        if told { return "" }
        if snoozed { return Tr.t("Snoozed") }
        let wait = [r.waitTag, r.waitWhen].filter { !$0.isEmpty }.map { Tr.t($0) }.joined(separator: " · ")
        return !wait.isEmpty ? wait : r.pill.map { Tr.t($0.label) } ?? (r.status.isEmpty ? "" : Tr.t(r.status))
    }
    private var detail: String {
        var out = place && !r.project.isEmpty ? [r.project] : []
        if r.kind == "swarm" && r.members > 0 { out.append(r.working > 0 ? "\(r.working)/\(r.members)" : "\(r.members)") }
        if let m = r.mark { out.append(dAway(m.short, m.away)) }
        if let more = [r.next, r.detail].first(where: { !$0.isEmpty }) { out.append(more) }
        return out.joined(separator: " · ")
    }
    private var symbol: String { r.kind == "reminder" ? "bell" : r.kind == "task" ? "checklist" : r.swarmRoom != nil ? "circle.hexagongrid" : r.chat ? "bubble.left" : "" }
    private var chosen: Bool { !selected.isEmpty && (r.nav == selected || r.swarmRoom == selected || projectMenu != nil && selected == "@project:" + r.key) }

    var body: some View {
        if let projectMenu {
            line.accessibilityIdentifier("data.section.waiting." + r.key)
                .contextMenu { if !r.menu.isEmpty { projectMenu(r) } }
                .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                    if !r.wake.isEmpty { Button { Task { await client.rowAct("project-wait", r.wake) } } label: { Label(Tr.t("Resume"), systemImage: "play") }.tint(Kit.accentFill) }
                }
        } else {
            line.rowSwipes(r, client)
                .contextMenu {
                    if status == .running && r.swarmRoom == nil && !r.off { Button(Tr.t("Stop"), systemImage: "stop.fill", role: .destructive) { stop(r) }.accessibilityIdentifier("home.bench.stop." + r.id) }
                    if place && !r.projectKey.isEmpty { Button(streamed(r.project), systemImage: "folder") { door.project(r.projectKey, r.project) } }
                    DSectionThreadMenu(r: r, client: client)
                }
        }
    }
    private var line: some View {
        VStack(alignment: .leading, spacing: 0) {
            BenchRow(title: r.title, status: status, word: word, detail: detail, trailing: !r.when.isEmpty ? r.when : snoozed ? Tr.mobile_snooze_wakes(time: r.ago) : r.ago,
                     symbol: symbol, strong: r.unread || r.word == "needs", pinned: r.pinned, press: open)
                .accessibilityIdentifier("data.section.thread." + r.id)
            if !r.refs.isEmpty || !r.actions.isEmpty { extras }
        }
        .opacity(r.off || r.faded ? 0.6 : 1)
        .kitListRow(selected: chosen)
        .accessibilityHint(r.tip)
    }
    private var extras: some View {
        FlowRow(spacing: Kit.Space.small) {
            ForEach(r.refs.prefix(3)) { ref in
                if let u = URL(string: ref.url), !ref.url.isEmpty {
                    Button { openURL(u) } label: { Text(verbatim: ref.label).font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.accent).frame(minWidth: Kit.touch, minHeight: Kit.touch, alignment: .leading).contentShape(Rectangle()) }.buttonStyle(.plain)
                }
                else if !ref.label.isEmpty { Text(verbatim: ref.label).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
            }
            ForEach(Array(r.actions.enumerated()), id: \.element.id) { _, a in
                Button(streamed(Tr.t(a.label))) { Task { await client.rowAct(a.action, a.value) } }.buttonStyle(.kitTinted).accessibilityIdentifier("data.section.waitact." + r.id + "." + a.label)
            }
        }
        // in line with the row's words; the touch area reaches into the space around it
        .padding(.leading, 24 + Kit.Space.medium).padding(.top, -Kit.Space.medium).padding(.bottom, r.actions.isEmpty ? -Kit.Space.tight : Kit.Space.small)
    }
    private func open() { door.open(r) }
}
extension HomeDoor {
    /// Where a row of the hub's lists leads: a swarm's page, a project's, or the thread.
    func open(_ r: DSecRow) {
        if r.off { return }
        if let room = r.swarmRoom { swarm(room, r.title) }
        else if r.nav.hasPrefix("@room:") { swarm(String(r.nav.dropFirst(6)), r.title) }
        else if r.kind == "wait" || r.kind == "project" || !r.key.isEmpty { if let k = [r.projectKey, r.key].first(where: { !$0.isEmpty }) { project(k, r.title) } }
        else if !r.nav.isEmpty { thread(r.nav) }
    }
}

private struct BenchRow: View {
    let title: String
    let status: KitStatus
    let word: String
    let detail: String
    let trailing: String
    var symbol = ""
    var strong = false
    var pinned = false
    let press: () -> Void
    var body: some View {
        Button(action: press) {
            KitRow(title: streamed(title), strong: strong, trailing: trailing) {
                Image(systemName: status == .idle && !symbol.isEmpty ? symbol : status.symbol).font(.subheadline.weight(.medium)).foregroundStyle(status.color).frame(minWidth: 24).accessibilityHidden(true)
            } detail: {
                if !word.isEmpty || !detail.isEmpty || pinned {
                    HStack(spacing: Kit.Space.tight) {
                        if pinned { Image(systemName: "pin.fill").font(.caption2).accessibilityLabel(Tr.t("Pinned")) }
                        line
                    }
                }
            }
        }
        .buttonStyle(.plain)
    }
    private var line: Text {
        let tail = word.isEmpty || detail.isEmpty ? detail : " · " + detail
        return Text(verbatim: word).foregroundStyle(status.color).fontWeight(.medium) + Text(verbatim: streamed(tail))
    }
}

extension Overview {
    /// Names and words of this computer's threads stay out of sight. Each paired computer has a switch of its own.
    func hides(_ hub: String) -> Bool { hubs.first { $0.key == hub }?.glance.streamer == true }
}

/// An agent at work on another paired computer, with its Stop.
private struct BenchAway: View {
    let client: DataClient
    let a: Overview.RowAt
    @State private var center = SurfaceCenter.shared
    @State private var asking = false
    var body: some View {
        let visible = center.overview.homeRun(a, streamer: client.streamer,
                                        hiddenTitle: Tr.k("surface.hidden.thread"), running: Tr.t("Running"))
        let title = visible.row.title
        let place = [visible.hubName, visible.row.owner].filter { !$0.isEmpty }.joined(separator: " · ")
        HStack(spacing: Kit.Space.small) {
            BenchRow(title: title, status: .running, word: Tr.t(visible.row.doing), detail: place, trailing: "") {
                client.openPush(thread: a.row.thread, ask: "", hub: a.hub)
            }.accessibilityIdentifier("home.away." + a.id)
            KitIconButton(symbol: "stop.fill", label: Tr.t("Stop") + " " + title, tint: Kit.bad) { asking = true }
                .disabled(center.sending[a.row.thread] != nil).accessibilityIdentifier("surface.needs.stop")
        }
        .confirmationDialog(Tr.surface_car_stop_ask(title: title), isPresented: $asking, titleVisibility: .visible) {
            Button(Tr.t("Stop"), role: .destructive) { Task { await center.stop(a.hub, thread: a.row.thread) } }
            Button(Tr.k("surface.stop.keep"), role: .cancel) {}
        }
    }
}

// MARK: what needs the person

/// One request at a time over the bar, with its answer. Put away, it is one line that still says how many wait.
private struct BenchDeck: View {
    let client: DataClient
    let asks: [BenchAsk]
    /// Too narrow for a request: how many wait, and a press for the list.
    let narrow: Bool
    let door: HomeDoor
    let all: () -> Void
    @State private var at = ""
    @AppStorage("home.deck.shut") private var shut = false
    @Environment(\.dynamicTypeSize) private var size

    /// The one on show stays while others come and go; when it is answered, the next takes its place.
    private var index: Int { asks.firstIndex { $0.id == at } ?? 0 }
    private var line: Bool { shut || narrow || size.isAccessibilitySize }
    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(spacing: 0) {
                Button(action: all) {
                    Label { Text(narrow ? "\(asks.count)" : Tr.surface_needs_count(n: asks.count)) } icon: { Image(systemName: KitStatus.needs.symbol) }.font(Kit.TypeRole.section).foregroundStyle(Kit.bad).dynamicTypeSize(...DynamicTypeSize.accessibility2)
                        .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityLabel(Tr.surface_needs_count(n: asks.count)).accessibilityIdentifier("surface.needs.all")
                if asks.count > 1 && !line {
                    KitIconButton(symbol: "chevron.left", label: Tr.t("Previous"), tint: Kit.secondary) { step(-1) }
                    Text(verbatim: "\(index + 1)/\(asks.count)").font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary)
                    KitIconButton(symbol: "chevron.right", label: Tr.t("Next"), tint: Kit.secondary) { step(1) }
                }
                if !size.isAccessibilitySize && !narrow {
                    KitIconButton(symbol: shut ? "chevron.up" : "chevron.down", label: Tr.t(shut ? "Expand" : "Collapse"), tint: Kit.secondary) { shut.toggle() }.accessibilityIdentifier("home.deck.fold")
                }
            }
            if !line, asks.indices.contains(index) {
                BenchAskBody(client: client, ask: asks[index], door: door, lines: 2).id(asks[index].id).transition(.opacity)
            }
        }
        .padding(.leading, Kit.Space.gutter).padding(.trailing, Kit.Space.small).padding(.top, Kit.Space.tight).padding(.bottom, line ? Kit.Space.tight : Kit.Space.medium)
        .kitFloating(in: RoundedRectangle(cornerRadius: Kit.Corner.sheet, style: .continuous))
        .kitAnimation(value: asks.indices.contains(index) ? asks[index].id : "").kitAnimation(Kit.Motion.move, value: shut)
        .kitHaptic(.pick, trigger: at)
        .accessibilityElement(children: .contain).accessibilityIdentifier("surface.needs.strip")
    }
    private func step(_ by: Int) { at = asks[(index + by + asks.count) % asks.count].id }
}

/// What is asked, by whom, and the answer. The same in the deck, in the full list and on the open half of a Duo.
private struct BenchAskBody: View {
    let client: DataClient
    let ask: BenchAsk
    let door: HomeDoor
    var lines: Int? = nil
    @State private var center = SurfaceCenter.shared
    var body: some View {
        switch ask {
        case .prompt(let card): DataSecondPromptCard(client: client, card: card)
        case .conflict(let card): DataMemoryConflictCard(client: client, card: card)
        case .bot(let b): plain(title: b.name, place: "", words: "", ask: center.overview.asks.first { $0.hub == client.usingKey && $0.ask.thread == b.thread }) { door.thread(b.thread) }
        case .far(let a):
            let hidden = center.overview.hides(a.hub)
            plain(title: hidden ? Tr.k("surface.needs.you") : a.ask.title, place: hidden ? "" : [a.hubName, a.ask.project].filter { !$0.isEmpty }.joined(separator: " · "), words: "", ask: a) { DataClient.shared.openPush(thread: a.ask.thread, ask: a.ask.id, hub: a.hub) }
        case .row(let r):
            if let room = r.swarmRoom, let need = r.need {
                DataSwarmNeedRow(client: client, r: r, need: need, room: room, openRoom: { door.swarm(room, r.title) }, openThread: door.thread)
            } else {
                plain(title: r.title, place: [r.pill.map { Tr.t($0.label) } ?? "", r.project, r.mark.map { dAway($0.short, $0.away) } ?? "", r.ago].filter { !$0.isEmpty }.joined(separator: " · "),
                      words: r.detail, ask: center.overview.asks.first { $0.hub == client.usingKey && $0.ask.thread == r.id }) { door.open(r) }
            }
        }
    }
    private func plain(title: String, place: String, words: String, ask: Overview.AskAt?, open: @escaping () -> Void) -> some View {
        let hidden = client.streamer || ask.map { center.overview.hides($0.hub) } == true
        let said = hidden ? Tr.k("surface.ask.hidden") : ask.map { $0.ask.quick ?? $0.ask.text } ?? words
        return VStack(alignment: .leading, spacing: Kit.Space.small) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    Text(verbatim: streamed(title)).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).lineLimit(lines)
                    if !place.isEmpty { Text(verbatim: streamed(place)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(lines) }
                    if !said.isEmpty {
                        Text(verbatim: said).font(ask?.ask.approval == true ? Font.mono(.footnote) : Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(lines)
                    }
                    if ask?.ask.approval == true, ask?.ask.risk == "high", !hidden { Label(Tr.k("surface.risk.high"), systemImage: "exclamationmark.shield.fill").font(Kit.TypeRole.meta).foregroundStyle(Kit.warn) }
                }
                .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(.plain)
            if let ask { BenchAnswers(a: ask, open: open) } else { Button(Tr.t("Open"), action: open).buttonStyle(KitButton(kind: .filled, wide: true)) }
        }
    }
}

/// Allow only where one tap may allow it; a risky one is opened and read first.
private struct BenchAnswers: View {
    let a: Overview.AskAt
    let open: () -> Void
    @State private var center = SurfaceCenter.shared
    @State private var allowed = 0
    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if let on = center.sending[a.ask.id] {
                HStack(spacing: Kit.Space.small) { ProgressView(); Text(Tr.k(on == "allow" ? "surface.allowing" : "surface.denying")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary) }.frame(minHeight: Kit.touch)
            } else {
                ViewThatFits(in: .horizontal) { HStack(spacing: Kit.Space.small) { buttons }; VStack(spacing: Kit.Space.small) { buttons } }
            }
            if let p = center.problem[a.ask.id] { Label(p, systemImage: "exclamationmark.triangle.fill").font(Kit.TypeRole.meta).foregroundStyle(Kit.bad).accessibilityIdentifier("surface.ask.problem") }
        }
        .kitHaptic(.sent, trigger: allowed)
    }
    @ViewBuilder private var buttons: some View {
        if a.ask.oneTap { Button(Tr.t("Allow")) { send(true) }.buttonStyle(KitButton(kind: .filled, wide: true)).accessibilityIdentifier("surface.allow") }
        // the filled one is always the first
        if a.ask.oneTap { deny; review } else { review; deny }
    }
    @ViewBuilder private var deny: some View {
        if a.ask.approval { Button(Tr.t("Deny")) { send(false) }.buttonStyle(KitButton(kind: .tinted, wide: true)).accessibilityIdentifier("surface.deny") }
    }
    private var review: some View {
        Button(a.ask.wantsReply ? Tr.t("Reply") : Tr.k("ask.review"), action: open).buttonStyle(KitButton(kind: a.ask.oneTap ? .tinted : .filled, wide: true)).accessibilityIdentifier("surface.review")
    }
    private func send(_ allow: Bool) { Task { if await center.answer(a, allow: allow), allow { allowed += 1 } } }
}

/// Every request, whole.
private struct BenchAsksPage: View {
    let client: DataClient
    let door: HomeDoor
    @State private var center = SurfaceCenter.shared
    @Environment(\.dismiss) private var dismiss
    private var closing: HomeDoor {
        HomeDoor(thread: { dismiss(); door.thread($0) }, swarm: { dismiss(); door.swarm($0, $1) }, project: { dismiss(); door.project($0, $1) }, search: {}, focus: {})
    }
    var body: some View {
        let asks = BenchAsk.all(client, HomeFeed(client: client), center.overview)
        NavigationStack {
            ScrollView {
                LazyVStack(spacing: Kit.Space.medium) {
                    if center.focus.narrows { FocusNote() }
                    if asks.isEmpty { Label(Tr.k("surface.needs.none"), systemImage: "checkmark.circle.fill").font(Kit.TypeRole.row).foregroundStyle(Kit.good).padding(.top, Kit.Space.section) }
                    ForEach(asks) { BenchAskBody(client: client, ask: $0, door: closing).kitCard() }
                }.padding(Kit.Space.gutter)
            }
            .background(Kit.ground).navigationTitle(Tr.k("surface.needs")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(Tr.t("Done")) { dismiss() } } }
            .refreshable { await client.refresh(); await center.load() }
        }
        .presentationDetents([.medium, .large]).accessibilityIdentifier("surface.needs.page")
    }
}

// MARK: the open half of an unfolded Duo

/// With no thread open: every request with its answer, then what runs, each with its Stop.
struct HomeBenchDetail: View {
    @Bindable var client: DataClient
    let bub: DBot?
    let door: HomeDoor
    let newThread: () -> Void
    @State private var center = SurfaceCenter.shared
    @State private var stopping: DSecRow?
    var body: some View {
        let feed = HomeFeed(client: client)
        let asks = BenchAsk.all(client, feed, center.overview)
        let away = center.overview.working.filter { $0.hub != client.usingKey }
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Kit.Space.medium) {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    Text(asks.isEmpty ? (feed.running.isEmpty && away.isEmpty ? Tr.t("All clear") : Tr.k("surface.needs.none")) : Tr.surface_needs_count(n: asks.count))
                        .font(Kit.TypeRole.screen).foregroundStyle(Kit.ink).accessibilityAddTraits(.isHeader)
                    // at the top: under ten requests nobody finds them
                    FlowRow(spacing: Kit.Space.small) {
                        Button(action: newThread) { Label(Tr.t("New thread"), systemImage: "plus") }.buttonStyle(KitButton(kind: asks.isEmpty ? .filled : .tinted)).accessibilityIdentifier("duo.welcome.new")
                        if let b = bub { Button(Tr.t("Talk to Bub")) { door.thread(b.thread) }.buttonStyle(.kitTinted).accessibilityIdentifier("duo.welcome.bub") }
                    }
                }
                ForEach(asks) { BenchAskBody(client: client, ask: $0, door: door, lines: 4).kitCard() }
                if !feed.running.isEmpty || !away.isEmpty {
                    KitSectionHeader(title: Tr.t("Running"), count: feed.running.count + away.count).padding(.top, Kit.Space.medium)
                    VStack(spacing: 0) {
                        ForEach(feed.running) { running($0, last: away.isEmpty && $0.id == feed.running.last?.id) }
                        ForEach(away) { a in
                            BenchAway(client: client, a: a).padding(.horizontal, Kit.Space.gutter)
                                .overlay(alignment: .bottom) { if a.id != away.last?.id { Kit.hairline.frame(height: 1).padding(.leading, Kit.Space.gutter) } }
                        }
                    }.kitCard(padding: 0)
                }
            }.padding(Kit.Space.gutter)
        }
        .background(Kit.ground).accessibilityIdentifier("home.bench.detail")
        .confirmationDialog(Tr.surface_car_stop_ask(title: center.overview.streamer ? Tr.k("surface.hidden.thread") : streamed(stopping?.title ?? "")), isPresented: Binding(get: { stopping != nil }, set: { if !$0 { stopping = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Stop"), role: .destructive) { if let r = stopping { Task { await center.stop(client.usingKey, thread: r.id) } } }
            Button(Tr.k("surface.stop.keep"), role: .cancel) {}
        }
    }
    private func running(_ r: DSecRow, last: Bool) -> some View {
        HStack(spacing: Kit.Space.small) {
            BenchRow(title: r.title, status: .running, word: r.pill.map { Tr.t($0.label) } ?? "", detail: [r.project, r.detail].filter { !$0.isEmpty }.joined(separator: " · "), trailing: r.ago) { door.open(r) }
            if r.swarmRoom == nil && !r.off {
                KitIconButton(symbol: "stop.fill", label: Tr.t("Stop") + " " + streamed(r.title), tint: Kit.bad) { stopping = r }.disabled(center.sending[r.id] != nil)
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .overlay(alignment: .bottom) { if !last { Kit.hairline.frame(height: 1).padding(.leading, Kit.Space.gutter) } }
    }
}
