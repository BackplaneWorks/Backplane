import SwiftUI

// Home as an inbox: what needs the person first, each request answered where it stands; then what runs; then the hub's other lists. Projects and the crew are
// one press away in the switch at the top. Bub, search and New stay at the bottom, under the thumb. The hub decides what is in each list and its order.

/// The three things home can show. The raw values are the hub's pane names, so a link that asks for a pane finds its place.
enum HomeScope: String, CaseIterable, Identifiable {
    case now = "focus", projects, crew
    var id: String { rawValue }
}

/// What a press on home does, handed in by the screen that owns the navigation.
struct HomeDoor {
    var thread: (String) -> Void
    var swarm: (String, String) -> Void      // room id, name
    var project: (String, String) -> Void    // key, title
    var search: () -> Void
    var focus: () -> Void
}

private enum InboxLook {
    /// Requests before "more": one whole with its answers, and where the screen is tall enough one as a row. What runs then starts on the first screen.
    static let whole = 1
    static let rows = 1
    /// Beside an open page, which has the answers: rows alone.
    static let besideRows = 3
    /// A list less high than this is a small phone's.
    static let short: CGFloat = 650
    static let running = 5
    /// Between the screen's edge and the cards; the narrow sidebar of an unfolded Duo spares half of it.
    static func side(_ beside: Bool) -> CGFloat { beside ? Kit.Space.small : Kit.Space.gutter }
    /// The bar under the thumb: larger than the least press, it is used blind.
    static let bar: CGFloat = 50
}

// MARK: the screen

struct HomeInbox<Projects: View, Crew: View, NewMenu: View, Top: View, ProjectMenu: View>: View {
    @Bindable var client: DataClient
    @Binding var scope: String
    let bub: DBot?
    let bubAsks: Bool
    let selected: String
    /// Beside an open page: narrower, and the page beside it holds the requests in full.
    let beside: Bool
    /// The system's bar at the side of a folded Duo already holds Bub, search and New.
    let barAtSide: Bool
    let focusOn: Bool
    let newBot: () -> Void
    /// A thread in the first project, or a chat where there is none: one press on +
    let newThread: () -> Void
    let door: HomeDoor
    @ViewBuilder let top: () -> Top
    @ViewBuilder let projects: () -> Projects
    @ViewBuilder let crew: () -> Crew
    @ViewBuilder let newMenu: () -> NewMenu
    /// A project row's long press
    @ViewBuilder let projectMenu: (DSecRow) -> ProjectMenu
    @State private var center = SurfaceCenter.shared
    @State private var allNeeds = false
    @State private var allRunning = false
    /// The thread whose Stop was pressed: asked first, its work in progress is lost.
    @State private var ending: Ending?
    /// Too narrow for a time and a link beside the title
    @State private var tight = false
    /// Too low for a request as a row between the whole one and what runs
    @State private var short = false
    @Environment(\.dynamicTypeSize) private var size
    @Environment(DuoDeck.self) private var deck: DuoDeck?

    /// The open half shows the overview with every request on it: this half leaves them out, and starts with what runs.
    private var covered: Bool { beside && deck?.depth == 0 }
    private var current: HomeScope { HomeScope(rawValue: scope) ?? .now }
    private var scopes: [HomeScope] {
        let hub = client.sideTabs.compactMap { HomeScope(rawValue: $0.id) }
        return hub + HomeScope.allCases.filter { !hub.contains($0) }
    }

    var body: some View {
        let feed = HomeFeed(client: client)
        ScrollViewReader { proxy in
            List {
                Section {
                    top()
                    if current == .now && !covered {
                        InboxTitle(count: InboxCount(client, feed, center.overview), small: beside) { jump(proxy) }.inboxRow()
                    }
                    picker.inboxRow(top: covered ? Kit.Space.small : 2)
                    if current == .now && focusOn { DataFocusHomeEntry(client: client, onOpen: door.focus).inboxRow() }
                }
                switch current {
                case .now: now(feed)
                case .projects: projects()
                case .crew:
                    Button(action: newBot) { Label(Tr.t("New bot"), systemImage: "plus") }.buttonStyle(.kitTinted)
                        .inboxRow(side: Kit.Space.gutter, bottom: Kit.Space.small).accessibilityIdentifier("data.crew.switch.new")
                    crew()
                }
                // The last row can stand clear of the bar and its fade
                Color.clear.frame(height: Kit.Space.large).inboxRow()
            }
            .kitList()
            .listSectionSpacing(Kit.Space.medium)
            .contentMargins(.horizontal, current == .now ? InboxLook.side(beside) - clear : 0, for: .scrollContent)
            .contentMargins(.top, Kit.Space.tight, for: .scrollContent)
            .environment(\.defaultMinListRowHeight, 1)
            .environment(\.inboxTight, tight)
            .environment(\.rowGround, Kit.ground) // (the rows of Projects and Crew, which older pages have on two other colours)
            .refreshable { await client.refresh() }
            .modifier(StopAsk(ending: $ending))
            .accessibilityIdentifier("data.home.panes")
            .padding(.horizontal, clear).background(Kit.ground)
        }
        .onChange(of: current, initial: true) { _, tab in
            if beside { deck?.sidebarListsRuns = tab == .now }
        }
        .onAppear { if beside { deck?.sidebarShowsInbox = true } }
        .onDisappear { if beside { deck?.sidebarListsRuns = false; deck?.sidebarShowsInbox = false } }
        .onGeometryChange(for: Bool.self) { $0.size.width < 280 } action: { tight = $0 }
        .onGeometryChange(for: Bool.self) { $0.size.height < InboxLook.short } action: { short = $0 }
        .safeAreaInset(edge: .bottom, spacing: 0) { if !barAtSide { bar } }
    }

    /// A list whose edge touches the safe area runs on under the system's bar at the side of a folded Duo, and takes its margins from the screen's edge.
    /// One point of distance keeps it beside the bar. The rest of the margin stays the list's own: with none it draws its groups square, with a line above and below.
    private var clear: CGFloat { barAtSide ? 1 : 0 }

    /// To the list of what runs, its head still in view.
    private func jump(_ proxy: ScrollViewProxy) {
        withAnimation(UIAccessibility.isReduceMotionEnabled ? nil : Kit.Motion.move) { proxy.scrollTo("inbox.running", anchor: UnitPoint(x: 0, y: 0.12)) }
    }

    private var picker: some View {
        KitSwitch(label: Tr.t("Tabs"), items: scopes.map { ($0.rawValue, title($0)) }, chosen: $scope, id: "home.scope").dChromeCap()
            .padding(.horizontal, current == .now ? 0 : InboxLook.side(beside))
            .contextMenu {
                ForEach(scopes) { s in
                    let rest = scopes.filter { $0 != s }
                    Menu(title(s)) {
                        Button(Tr.t("Move to top")) { order([s] + rest) }
                        Button(Tr.t("Move to bottom")) { order(rest + [s]) }
                    }
                }
            }
    }
    private func order(_ s: [HomeScope]) { Task { await client.sidebarAct("tabs-order", s.map(\.rawValue).joined(separator: ",")) } }
    private func title(_ s: HomeScope) -> String {
        let t = client.sideTabs.first { $0.id == s.rawValue }?.title ?? ""
        if !t.isEmpty { return streamed(Tr.t(t)) }
        switch s {
        case .now: return Tr.t("Focus")
        case .projects: return Tr.t("Projects")
        case .crew: return Tr.t("Crew")
        }
    }

    // MARK: now

    private func section(_ id: String) -> DSection? { client.sections.first { $0.id == id } }
    @ViewBuilder private func now(_ feed: HomeFeed) -> some View {
        if !covered { needs(feed) }
        running(feed.running)
        ForEach(rest) { s in rows(of: s) }
    }

    /// The first request that can be answered where it stands, whole, and one more as a row; on a press all of them whole, in the hub's order.
    @ViewBuilder private func needs(_ feed: HomeFeed) -> some View {
        let all = InboxNeed.all(client, feed, center.overview)
        let cards = allNeeds ? all : beside ? [] : Array(all.filter(\.answerable).prefix(InboxLook.whole))
        let waiting = all.filter { n in !cards.contains { $0.id == n.id } }
        let lines = allNeeds ? [] : Array(waiting.prefix(beside ? InboxLook.besideRows : cards.isEmpty ? InboxLook.whole + InboxLook.rows : short || size.isAccessibilitySize ? 0 : InboxLook.rows))
        let hidden = all.count - cards.count - lines.count
        let s = section("needs")
        if client.secondPrompt?.card != nil || !client.memoryCards.isEmpty || !cards.isEmpty {
            Section {
                if let prompt = client.secondPrompt?.card { DataSecondPromptCard(client: client, card: prompt).inboxCard().inboxRow(bottom: Kit.Space.small) }
                ForEach(client.memoryCards) { DataMemoryConflictCard(client: client, card: $0).inboxCard().inboxRow(bottom: Kit.Space.small) }
                ForEach(cards) { n in card(n).inboxRow(bottom: n.id == cards.last?.id ? 0 : Kit.Space.small) }
            }
        }
        if !lines.isEmpty || hidden > 0 || (s?.more ?? 0) > 0 || s?.headAction != nil {
            Section {
                ForEach(lines) { line($0) }
                if hidden > 0 { more(hidden, id: "home.needs.more") { allNeeds = true } }
                if let s { InboxNeedsTail(client: client, s: s, more: hidden == 0).kitListRow() }
            }
        }
    }
    @ViewBuilder private func card(_ n: InboxNeed) -> some View {
        switch n {
        case .row(let r, _): InboxNeedCard(client: client, need: n, door: door).threadPress(r, client, door)
        default: InboxNeedCard(client: client, need: n, door: door)
        }
    }
    @ViewBuilder private func line(_ n: InboxNeed) -> some View {
        switch n {
        case .row(let r, _): line(r)
        default: InboxNeedLine(client: client, need: n, door: door, chosen: n.thread == selected && !selected.isEmpty).kitListRow(selected: n.thread == selected && !selected.isEmpty)
        }
    }

    /// What runs on the other paired computers, as far as they answered.
    private var away: [Overview.RowAt] { center.overview.working(beyond: client.usingKey) }

    @ViewBuilder private func running(_ all: [DSecRow]) -> some View {
        let s = section("running"), first = allRunning ? all : Array(all.prefix(InboxLook.running))
        let far = allRunning ? away : Array(away.prefix(InboxLook.running - first.count)), hidden = all.count + away.count - first.count - far.count
        if !all.isEmpty || (s?.count ?? 0) > 0 || !away.isEmpty {
            Section {
                ForEach(first) { r in if r.id == first.first?.id { line(r).id("inbox.running") } else { line(r) } }
                ForEach(far) { a in
                    if first.isEmpty && a.id == far.first?.id { AwayLine(client: client, a: a) { ending = $0 }.kitListRow().id("inbox.running") }
                    else { AwayLine(client: client, a: a) { ending = $0 }.kitListRow() }
                }
                if hidden > 0 { more(hidden, id: "home.running.more") { allRunning = true } }
                else if let s, s.more > 0, !s.toggle.isEmpty { more(s.more, id: "home.more.running") { client.toggleSection(s.toggle) } }
            } header: {
                InboxHead(title: Tr.t("Running"), count: max(all.count, s?.count ?? 0) + away.count, open: s?.fold == true ? s?.open : nil, act: s?.headAction,
                          toggle: { if let s { client.toggleSection(s.toggle) } }, press: act).inboxHead().accessibilityIdentifier("data.section.running")
            }
        }
    }

    /// The hub's other lists on this tab, in its order.
    private var rest: [DSection] {
        client.sections.filter { Home.tab(section: $0.id, kind: $0.kind, tab: $0.tab) == .inbox && $0.id != "needs" && $0.id != "running" }
    }

    @ViewBuilder private func rows(of s: DSection) -> some View {
        if s.kind == "note" {
            Section { DataNoteSection(s: s, onHeadAct: act).kitListRow() }
        } else {
            Section {
                ForEach(s.rows) { r in
                    if s.kind == "agenda" {
                        InboxLine(title: r.title, word: Tr.t(r.status), tone: "", place: r.project, time: r.when, symbol: r.kind == "reminder" ? "bell" : "checklist", chosen: false) { open(r) }
                            .disabled(r.nav.isEmpty).kitListRow()
                    } else if s.kind == "waiting" && (r.kind == "project" || !r.key.isEmpty) {
                        InboxLine(r: r, chosen: selected == "@project:" + r.key, press: act) { door.project(r.key, r.title) }
                            .kitListRow(selected: selected == "@project:" + r.key).accessibilityIdentifier("data.section.waiting." + r.key)
                            .contextMenu { if !r.menu.isEmpty { projectMenu(r) } }
                            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                if !r.wake.isEmpty { Button { Task { await client.rowAct("project-wait", r.wake) } } label: { Label(Tr.t("Resume"), systemImage: "play") }.tint(Kit.accentFill) }
                            }
                    } else { line(r) }
                }
                if s.more > 0 && !s.toggle.isEmpty { more(s.more, id: "home.more." + s.id) { client.toggleSection(s.toggle) } }
            } header: {
                InboxHead(title: SidebarText.section(s.title, id: s.id), count: s.count, open: s.fold ? s.open : nil, act: s.headAction, toggle: { client.toggleSection(s.toggle) }, press: act)
                    .inboxHead().accessibilityIdentifier("data.section." + s.id)
            }
        }
    }
    private func act(_ a: DSecAction) { Task { await client.rowAct(a.action, a.value) } }

    private func line(_ r: DSecRow) -> some View {
        let chosen = !selected.isEmpty && (r.nav == selected || r.swarmRoom == selected)
        return InboxLine(r: r, chosen: chosen, press: act) { open(r) }
            .kitListRow(selected: chosen)
            .threadPress(r, client, door, stop: r.pill?.tone == "run" && r.swarmRoom == nil && !r.off ? { ending = Ending(hub: client.usingKey, thread: r.id, title: r.title) } : nil)
            .accessibilityIdentifier("data.section.thread." + r.id)
    }
    private func open(_ r: DSecRow) {
        door.open(r)
    }
    private func more(_ n: Int, id: String, _ show: @escaping () -> Void) -> some View {
        Button { withAnimation(UIAccessibility.isReduceMotionEnabled ? nil : Kit.Motion.move) { show() } } label: {
            Text(Tr.gpui_mgmt_checks_more(n: n)).font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.accent)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain).kitListRow().accessibilityIdentifier(id)
    }

    // MARK: the bar under the thumb

    /// With the word Search where it fits; three symbols in the narrow sidebar of three columns.
    private var bar: some View {
        ViewThatFits(in: .horizontal) { barRow(words: true); barRow(words: false) }
            .buttonStyle(.plain).dChromeCap().padding(.vertical, Kit.Space.small)
            .background {
                // Solid from the bar's own top edge down: no row reads through or between its parts
                VStack(spacing: 0) { LinearGradient(colors: [Kit.ground.opacity(0), Kit.ground], startPoint: .top, endPoint: .bottom).frame(height: Kit.Space.large); Kit.ground }
                    .padding(.top, -Kit.Space.large).ignoresSafeArea(edges: .bottom).allowsHitTesting(false)
            }
    }
    private func barRow(words: Bool) -> some View {
        let side = words ? InboxLook.bar : Kit.touch
        return HStack(spacing: words ? 10 : Kit.Space.tight) {
            if let b = bub {
                Button { door.thread(b.thread) } label: {
                    Group {
                        if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: words ? 34 : 30, bouncing: bubAsks) }
                        else { Text(verbatim: "@").dmono(18, bold: true).foregroundStyle(Kit.accent) }
                    }
                    .frame(width: side, height: side).kitFloating(in: Circle())
                    .overlay(alignment: .topTrailing) { if bubAsks { Circle().fill(Kit.bad).frame(width: 10, height: 10).offset(x: -3, y: 3) } }
                }
                .accessibilityLabel(streamed(b.name)).accessibilityValue(bubAsks ? Tr.t("Needs you") : "").accessibilityIdentifier("data.home.bub")
            }
            if !words { Spacer(minLength: 0) }
            if client.has("search") {
                Button(action: door.search) {
                    HStack(spacing: Kit.Space.small) {
                        Image(systemName: "magnifyingglass").font(.body.weight(.medium))
                        if words { Text(Tr.t("Search")).font(Kit.TypeRole.row).fixedSize(); Spacer(minLength: 0) }
                    }
                    .foregroundStyle(Kit.secondary).padding(.horizontal, words ? Kit.Space.gutter : 0)
                    .frame(minWidth: side, maxWidth: words ? .infinity : side, minHeight: side).contentShape(Capsule()).kitFloating(in: Capsule())
                }
                .accessibilityLabel(Tr.t("Search")).accessibilityIdentifier("data.home.search")
            }
            if !words || !client.has("search") { Spacer(minLength: 0) }
            NewPlus(start: newThread) { newMenu() } face: {
                Image(systemName: "plus").font(.title3.weight(.semibold)).foregroundStyle(Kit.onAccent)
                    .frame(width: side, height: side).background(Kit.accentFill, in: Circle()).contentShape(Circle())
            }
            .accessibilityIdentifier("data.new")
        }
        .padding(.horizontal, words ? Kit.Space.gutter : Kit.Space.small)
    }
}

// MARK: pieces

/// The + of the redesigned home: a press starts a thread, a hold lists everything that can be new. VoiceOver has the list as actions.
struct NewPlus<Items: View, Face: View>: View {
    let start: () -> Void
    @ViewBuilder let items: () -> Items
    @ViewBuilder let face: () -> Face
    var body: some View {
        Menu { items() } label: { face() } primaryAction: { start() }
            .accessibilityLabel(Tr.t("New thread")).accessibilityActions { items() }
    }
}

/// How much waits and runs, here and on the other paired computers: the hub's own counts where it folds or shortens a list.
private struct InboxCount {
    let needs: Int, running: Int
    @MainActor init(_ client: DataClient, _ feed: HomeFeed, _ o: Overview) {
        func hub(_ id: String) -> Int { client.sections.first { $0.id == id }?.count ?? 0 }
        needs = Home.needsBadge(max(feed.needs.count, hub("needs")) + feed.waitingBots.count + o.asks(beyond: client.usingKey).count, prompt: client.secondPrompt?.card != nil, conflicts: client.memoryCards.count)
        running = max(feed.running.count, hub("running")) + o.working(beyond: client.usingKey).count
    }
}
/// The state of the work in one line: how many things wait, and what runs.
private struct InboxTitle: View {
    let count: InboxCount
    let small: Bool
    /// To the list of what runs; nil where that list is not on the page.
    var toRunning: (() -> Void)?
    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.medium) { head.fixedSize(); Spacer(minLength: 0); work.fixedSize() }
            VStack(alignment: .leading, spacing: 0) { head; work }
        }
        .lineLimit(1).minimumScaleFactor(0.7).dChromeCap().frame(maxWidth: .infinity, alignment: .leading).padding(.top, Kit.Space.tight)
    }
    private var head: some View {
        Text(count.needs > 0 ? Tr.surface_needs_count(n: count.needs) : count.running > 0 ? Tr.k("surface.needs.none") : Tr.t("All clear"))
            .font(small ? Kit.TypeRole.title : Kit.TypeRole.screen).foregroundStyle(Kit.ink).contentTransition(.numericText())
            .accessibilityAddTraits(.isHeader).accessibilityIdentifier("home.title")
    }
    @ViewBuilder private var work: some View {
        if count.running > 0, let toRunning {
            Button(action: toRunning) {
                HStack(spacing: Kit.Space.small) { RunningMark().accessibilityHidden(true); Text(Tr.ios_sections_running(n: count.running)); Image(systemName: "chevron.down").font(Kit.TypeRole.meta).accessibilityHidden(true) }
                    .font(Kit.TypeRole.detail.weight(.semibold)).foregroundStyle(Kit.accent).frame(minHeight: Kit.touch).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("home.title.running")
        } else {
            Text(count.running > 0 ? Tr.ios_sections_running(n: count.running) : Tr.k("surface.threads.none")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
        }
    }
}

/// A list's head: a word in plain case, its count, and the one thing the hub offers to do with the whole list.
private struct InboxHead: View {
    let title: String
    let count: Int
    /// nil for a list that does not fold
    var open: Bool?
    var act: DSecAction?
    var toggle: () -> Void = {}
    var press: (DSecAction) -> Void = { _ in }
    var body: some View {
        HStack(spacing: 8) {
            if let open {
                Button(action: toggle) { HStack(spacing: 8) { words; Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Kit.secondary) }.frame(minHeight: 44).contentShape(Rectangle()) }
                    .buttonStyle(.plain)
            } else { words.frame(minHeight: 44) }
            Spacer(minLength: 4)
            if let act, !act.label.isEmpty {
                Button(streamed(Tr.t(act.label))) { press(act) }.font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.accent)
                    .buttonStyle(.plain).frame(minWidth: 44, minHeight: 44)
            }
        }
        .textCase(nil).dChromeCap()
    }
    private var words: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(title).font(Kit.TypeRole.section).foregroundStyle(Kit.ink).lineLimit(1)
            Text(verbatim: "\(count)").font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
        }.accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
    }
}

/// One thing that waits on the person. The list and the open half of a Duo both draw these, so their counts agree.
private enum InboxNeed: Identifiable {
    /// A thread of this hub, with its request when the hub sent the words of it
    case row(DSecRow, Overview.AskAt?)
    case swarm(DSecRow, DSwarmNeed, room: String)
    case bot(DBot, Overview.AskAt?)
    /// On another paired computer
    case far(Overview.AskAt)
    var id: String {
        switch self {
        case .row(let r, _), .swarm(let r, _, _): r.id
        case .bot(let b, _): "bot." + b.id
        case .far(let a): "far." + a.hub + "." + a.ask.id
        }
    }
    var thread: String {
        switch self {
        case .row(let r, _): r.nav
        case .swarm(_, _, let room): room
        case .bot(let b, _): b.thread
        case .far(let a): a.ask.thread
        }
    }
    var ask: Overview.AskAt? {
        switch self {
        case .row(_, let a), .bot(_, let a): a
        case .far(let a): a
        case .swarm: nil
        }
    }
    /// It has an answer that is one press. A question is answered in words, in its thread: its row opens it.
    var answerable: Bool {
        if case .swarm(_, let need, let room) = self { return !Swarm.buttons(need, rowRoom: room).isEmpty }
        return ask?.ask.approval == true
    }
    @MainActor static func all(_ client: DataClient, _ feed: HomeFeed, _ o: Overview) -> [InboxNeed] {
        func ask(_ thread: String) -> Overview.AskAt? { o.asks.first { $0.hub == client.usingKey && $0.ask.thread == thread } }
        var all: [InboxNeed] = []
        for r in feed.needs {
            if let room = r.swarmRoom, let n = r.need { all.append(.swarm(r, n, room: room)) } else { all.append(.row(r, ask(r.id))) }
        }
        for b in feed.waitingBots { all.append(.bot(b, ask(b.thread))) }
        for a in o.asks(beyond: client.usingKey) { all.append(.far(a)) }
        return all
    }
    /// What it says: its name, where it is, since when, and the words of the request. Streamer Mode on its computer keeps all but the first back.
    @MainActor func said(_ client: DataClient, _ o: Overview) -> (title: String, place: String, time: String, words: String, hidden: Bool) {
        let hidden = client.streamer || ask.map { o.hides($0.hub) } == true
        let asked = ask.map { $0.ask.quick ?? $0.ask.text } ?? ""
        func words(_ rest: String...) -> String { hidden ? Tr.k("surface.ask.hidden") : ([asked] + rest).first { !$0.isEmpty } ?? "" }
        switch self {
        case .row(let r, _): return (r.title, Self.place(r), r.ago, words(r.detail, r.next), hidden)
        case .swarm(let r, let n, _): return (r.title, Self.place(r), r.ago, Tr.t(n.line), hidden)
        case .bot(let b, _): return (b.name, "", "", ask == nil ? "" : words(), hidden)
        case .far(let a):
            if hidden { return (Tr.k("surface.hidden.thread"), "", "", words(), true) }
            return (a.ask.title, [a.hubName, a.ask.project].filter { !$0.isEmpty }.joined(separator: " · "), "", words(), false)
        }
    }
    @MainActor private static func place(_ r: DSecRow) -> String { [r.project, r.mark.map { dAway($0.short, $0.away) } ?? ""].filter { !$0.isEmpty }.joined(separator: " · ") }
    @MainActor func open(_ client: DataClient, _ door: HomeDoor) {
        switch self {
        case .row(let r, _): door.open(r)
        case .swarm(let r, _, let room): if !r.off { door.swarm(room, r.title) }
        case .bot(let b, _): door.thread(b.thread)
        case .far(let a): client.openPush(thread: a.ask.thread, ask: a.ask.id, hub: a.hub)
        }
    }
}

/// A request whole: whose, what it asks, and its answers.
private struct InboxNeedCard: View {
    let client: DataClient
    let need: InboxNeed
    let door: HomeDoor
    @State private var center = SurfaceCenter.shared
    private var off: Bool { if case .row(let r, _) = need { r.off } else if case .swarm(let r, _, _) = need { r.off } else { false } }
    private var actions: [DSecAction] { if case .row(let r, _) = need { r.actions } else { [] } }
    private func action(_ a: DSecAction) -> some View {
        Button(streamed(Tr.t(a.label))) { Task { await client.rowAct(a.action, a.value) } }.buttonStyle(KitButton(kind: .tinted, wide: true))
    }
    private var status: (symbol: String, word: String, color: Color) {
        if case .row(let r, _) = need, let p = r.pill { return (p.symbol, Tr.t(p.label), KitStatus(tone: p.tone).color) }
        return (KitStatus.needs.symbol, Tr.t("Needs you"), Kit.bad)
    }
    var body: some View {
        let said = need.said(client, center.overview), status = status, ask = need.ask?.ask
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            Button { need.open(client, door) } label: {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    HStack(spacing: Kit.Space.small) {
                        HStack(spacing: Kit.Space.tight) { Image(systemName: status.symbol).imageScale(.small); Text(status.word) }.fontWeight(.semibold).foregroundStyle(status.color).fixedSize()
                        Text(said.place).lineLimit(1).minimumScaleFactor(0.75)
                        Spacer(minLength: 0)
                        Text(said.time).lineLimit(1).fixedSize()
                    }.font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).dChromeCap()
                    Text(said.title).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true).dChromeCap()
                    if !said.words.isEmpty {
                        if ask?.approval == true && !said.hidden {
                            // What one press allows is never shortened
                            InboxCommand(words: said.words).foregroundStyle(Kit.ink).lineLimit(ask?.oneTap == true ? nil : 4).dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                                .padding(.horizontal, Kit.Space.medium).padding(.vertical, Kit.Space.small).frame(maxWidth: .infinity, alignment: .leading)
                                .background(Kit.ground, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                        } else { Text(said.words).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(4).dChromeCap() }
                    }
                    if ask?.approval == true, ask?.risk == "high", !said.hidden {
                        Label(Tr.k("surface.risk.high"), systemImage: "exclamationmark.shield.fill").font(Kit.TypeRole.meta.weight(.medium)).foregroundStyle(Kit.warn).dChromeCap()
                    }
                }
                .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("data.section.thread." + need.id)
            if case .swarm(let r, let n, let room) = need { InboxSwarmAnswers(client: client, r: r, need: n, room: room, door: door) }
            else if let a = need.ask { InboxAnswers(a: a) { need.open(client, door) } }
            else if !actions.isEmpty {
                AnswerRow { ForEach(actions.prefix(1)) { action($0) } } others: { ForEach(actions.dropFirst()) { action($0) } }
            } else { Button(Tr.t("Open")) { need.open(client, door) }.buttonStyle(KitButton(kind: .tinted, wide: true)).dChromeCap() }
            if case .row(let r, _) = need, r.refs.contains(where: { !$0.url.isEmpty }) {
                // Each is a whole press high; the words stand as close as the card's other parts
                FlowRow(spacing: Kit.Space.gutter) {
                    ForEach(r.refs) { ref in
                        if let u = URL(string: ref.url), !ref.url.isEmpty {
                            Link(destination: u) {
                                Text(ref.label).font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.accent).lineLimit(1)
                                    .frame(minWidth: Kit.touch, minHeight: Kit.touch, alignment: .leading).contentShape(Rectangle())
                            }.buttonStyle(.plain).dChromeCap() // (a style of its own: else a list row takes the press for all its buttons)
                        }
                    }
                }.padding(.vertical, -Kit.Space.medium)
            }
        }
        .padding(Kit.Space.gutter).inboxCard().opacity(off ? 0.55 : 1)
        .accessibilityElement(children: .contain).accessibilityIdentifier("home.need." + need.id)
    }
}

/// A command in mono. `Font.mono(style)` follows the phone's text size alone; this one also keeps to a limit set around it, so the answers stay in sight.
private struct InboxCommand: View {
    let words: String
    @ScaledMetric(relativeTo: .footnote) private var size: CGFloat = 13
    var body: some View { Text(words).font(Font.mono(size: size)) }
}

/// A request as a row: pressed, it opens where it is answered.
private struct InboxNeedLine: View {
    let client: DataClient
    let need: InboxNeed
    let door: HomeDoor
    let chosen: Bool
    @State private var center = SurfaceCenter.shared
    var body: some View {
        let said = need.said(client, center.overview)
        InboxLine(title: said.title, word: said.hidden ? "" : Tr.t("Needs you"), tone: "bad", place: said.place, time: said.time, symbol: KitStatus.needs.symbol, detail: said.words, chosen: chosen) { need.open(client, door) }
            .accessibilityIdentifier("home.need." + need.id)
    }
}

/// The hub's own "more" and the one thing it offers to do with all requests.
private struct InboxNeedsTail: View {
    let client: DataClient
    let s: DSection
    let more: Bool
    var body: some View {
        if more && s.more > 0 && !s.toggle.isEmpty {
            Button(Tr.gpui_mgmt_checks_more(n: s.more)) { client.toggleSection(s.toggle) }.buttonStyle(.kitPlain).accessibilityIdentifier("home.more.needs")
        }
        if let a = s.headAction, !a.label.isEmpty { Button(streamed(Tr.t(a.label))) { Task { await client.rowAct(a.action, a.value) } }.buttonStyle(.kitPlain) }
    }
}

/// Side by side where every word fits, all at the same text size: the full one or one a little smaller. Else the first as wide as the card, over the others.
private struct AnswerRow<First: View, Others: View>: View {
    @ViewBuilder let first: () -> First
    @ViewBuilder let others: () -> Others
    var body: some View {
        ViewThatFits(in: .horizontal) {
            EvenRow { first(); others() }
            EvenRow { first(); others() }.dynamicTypeSize(...DynamicTypeSize.xxLarge)
            EvenRow { first(); others() }.dynamicTypeSize(...DynamicTypeSize.xLarge)
            VStack(spacing: Kit.Space.small) { first(); EvenRow { others() } }
            VStack(spacing: Kit.Space.small) { first(); others() }
        }
        .lineLimit(1).dynamicTypeSize(...DynamicTypeSize.xxxLarge) // (one line on a phone at every text size, so none is under the bar)
    }
}
/// Buttons of one width. It asks for room for the widest word in every one, so `ViewThatFits` does not take a row that cuts a word, as it does
/// with an `HStack`: that one asks for the sum of the words and then shares the room evenly.
private struct EvenRow: Layout {
    private let gap = Kit.Space.small
    private func need(_ views: Subviews) -> CGFloat { views.map { $0.sizeThatFits(.unspecified).width }.max() ?? 0 }
    private func each(_ width: CGFloat, _ n: Int) -> CGFloat { max(0, (width - gap * CGFloat(n - 1)) / CGFloat(n)) }
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard !subviews.isEmpty else { return .zero }
        let n = subviews.count, least = need(subviews) * CGFloat(n) + gap * CGFloat(n - 1)
        let width = proposal.width.flatMap { $0.isFinite ? max($0, least) : nil } ?? least
        let one = ProposedViewSize(width: each(width, n), height: nil)
        return CGSize(width: width, height: subviews.map { $0.sizeThatFits(one).height }.max() ?? 0)
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard !subviews.isEmpty else { return }
        let w = each(bounds.width, subviews.count)
        for (i, v) in subviews.enumerated() {
            v.place(at: CGPoint(x: bounds.minX + CGFloat(i) * (w + gap), y: bounds.minY), proposal: ProposedViewSize(width: w, height: bounds.height))
        }
    }
}

/// Allow only where one press may allow it; a risky request is opened and read first. A refusal by the hub stays until the next press.
private struct InboxAnswers: View {
    let a: Overview.AskAt
    let open: () -> Void
    @State private var center = SurfaceCenter.shared
    @State private var sent = 0
    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if let on = center.sending[a.ask.id] {
                HStack(spacing: Kit.Space.small) { ProgressView(); Text(Tr.k(on == "allow" ? "surface.allowing" : "surface.denying")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary) }.frame(minHeight: Kit.touch)
            } else if a.ask.oneTap {
                AnswerRow { Button(Tr.t("Allow")) { send(true) }.buttonStyle(KitButton(kind: .filled, wide: true)).accessibilityIdentifier("surface.allow") } others: { deny; review }
            } else {
                AnswerRow { review } others: { deny }
            }
            if let p = center.problem[a.ask.id] {
                Label(p, systemImage: "exclamationmark.triangle.fill").font(Kit.TypeRole.meta).foregroundStyle(Kit.bad).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("surface.ask.problem")
            }
        }
        .kitHaptic(.sent, trigger: sent)
    }
    @ViewBuilder private var deny: some View {
        if a.ask.approval { Button(Tr.t("Deny")) { send(false) }.buttonStyle(KitButton(kind: .tinted, wide: true)).accessibilityIdentifier("surface.deny") }
    }
    private var review: some View {
        Button(a.ask.wantsReply ? Tr.t("Reply") : Tr.k("ask.review"), action: open).buttonStyle(KitButton(kind: a.ask.oneTap ? .tinted : .filled, wide: true)).accessibilityIdentifier("surface.review")
    }
    private func send(_ allow: Bool) { Task { if await center.answer(a, allow: allow), allow { sent += 1 } } }
}

/// What the hub offers for a swarm that waits.
private struct InboxSwarmAnswers: View {
    let client: DataClient
    let r: DSecRow
    let need: DSwarmNeed
    let room: String
    let door: HomeDoor
    @State private var busy = false
    @State private var error = ""
    var body: some View {
        let all = Swarm.buttons(need, rowRoom: room)
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            AnswerRow { ForEach(all.prefix(1)) { button($0, .filled) } } others: { ForEach(all.dropFirst()) { button($0, .tinted) } }.disabled(busy)
            if !error.isEmpty { Text(error).font(Kit.TypeRole.meta).foregroundStyle(Kit.bad).accessibilityIdentifier("data.section.need.error." + r.id) }
        }
    }
    private func button(_ a: DSwarmNeedAct, _ kind: KitButton.Kind) -> some View {
        Button(streamed(Tr.t(a.label))) { press(a) }.buttonStyle(KitButton(kind: kind, wide: true)).accessibilityIdentifier("data.section.need." + a.act + "." + r.id)
    }
    private func press(_ a: DSwarmNeedAct) {
        switch Swarm.press(a, rowRoom: room) {
        case .board?: door.swarm(room, r.title)
        case .thread(let t)?: door.thread(t)
        case .request(let p)?:
            busy = true; error = ""
            Task {
                do {
                    switch try await client.swarmNeedAct(p) {
                    case .account(let id)?: client.pushAccount = id
                    case .thread(let t)?: door.thread(t)
                    case nil: break
                    }
                } catch { self.error = error.localizedDescription }
                busy = false
            }
        case nil: break
        }
    }
}

private struct InboxTightKey: EnvironmentKey { static let defaultValue = false }
private extension EnvironmentValues {
    /// A column too narrow for anything beside a row's title
    var inboxTight: Bool { get { self[InboxTightKey.self] } set { self[InboxTightKey.self] = newValue } }
}

/// A thread in one or two lines: its name leads, its state and place follow.
private struct InboxLine: View {
    let title: String
    let word: String
    let tone: String
    let place: String
    let time: String
    var symbol = ""
    var unread = false
    var pinned = false
    var detail = ""
    var refs: [DSecRef] = []
    var actions: [DSecAction] = []
    var faded = false
    let chosen: Bool
    var press: (DSecAction) -> Void = { _ in }
    let open: () -> Void
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.inboxTight) private var tight

    /// Nothing beside the title: its time and links go under it.
    private var stacked: Bool { size.isAccessibilitySize || tight }
    private struct Link: Identifiable { let ref: DSecRef; let url: URL; var id: String { ref.id } }
    private var links: [Link] { refs.compactMap { r in r.url.isEmpty ? nil : URL(string: r.url).map { Link(ref: r, url: $0) } } }
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 0) {
                main
                if !stacked && !links.isEmpty { link { VStack(alignment: .trailing, spacing: 2) { clock; linkWords }.padding(.vertical, 10).padding(.leading, Kit.Space.small) } }
            }
            if !words.isEmpty || !actions.isEmpty || (stacked && !links.isEmpty) {
                FlowRow(spacing: Kit.Space.small) {
                    if stacked && !links.isEmpty { link { linkWords } }
                    ForEach(words) { Text($0.label).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
                    ForEach(actions) { a in Button(streamed(Tr.t(a.label))) { press(a) }.buttonStyle(.kitTinted) }
                }
                // A link alone is as high as a press; its words stand close under the row's
                .padding(.leading, 28).padding(.top, actions.isEmpty && words.isEmpty ? -10 : 0).padding(.bottom, actions.isEmpty && words.isEmpty ? 0 : Kit.Space.small)
            }
        }
        .opacity(faded ? 0.55 : 1)
    }
    private var main: some View {
        Button(action: open) {
            HStack(alignment: .top, spacing: Kit.Space.small) {
                mark.frame(width: 20, height: 22)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(title).font(unread || tone == "bad" ? Kit.TypeRole.rowStrong : Kit.TypeRole.row).foregroundStyle(Kit.ink).lineLimit(size.isAccessibilitySize ? 4 : tone == "bad" ? 3 : 2)
                        if pinned { Image(systemName: "pin.fill").font(.system(size: 10)).foregroundStyle(Kit.secondary).accessibilityLabel(Tr.t("Pinned")) }
                    }
                    if !under.characters.isEmpty { Text(under).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(size.isAccessibilitySize ? 3 : tight || tone == "bad" ? 2 : 1) }
                }
                Spacer(minLength: Kit.Space.tight)
                if !stacked && links.isEmpty { clock }
            }
            .multilineTextAlignment(.leading).padding(.vertical, 10).frame(maxWidth: .infinity, minHeight: 48, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityValue(stacked ? "" : time).accessibilityAddTraits(chosen ? .isSelected : [])
    }
    /// What the hub names without an address: a word, no press.
    private var words: [DSecRef] { refs.filter { r in !r.label.isEmpty && !links.contains { $0.ref.id == r.id } } }
    private var clock: some View { Text(time).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary).lineLimit(1).fixedSize().dChromeCap().accessibilityHidden(true) }
    private var linkWords: some View {
        HStack(spacing: Kit.Space.tight) {
            Text(links.first?.ref.label ?? "").foregroundStyle(Kit.accent)
            if links.count > 1 { Text(verbatim: "+\(links.count - 1)").foregroundStyle(Kit.secondary) }
        }.font(Kit.TypeRole.meta.weight(.medium)).lineLimit(1).fixedSize().dChromeCap()
    }
    /// Its pull request; with more than one, a list of them.
    @ViewBuilder private func link<L: View>(@ViewBuilder _ label: () -> L) -> some View {
        let face = label().frame(minWidth: Kit.touch, minHeight: Kit.touch, alignment: stacked ? .leading : .topTrailing).contentShape(Rectangle())
        if links.count == 1, let one = links.first {
            Button { openURL(one.url) } label: { face }.buttonStyle(.plain).accessibilityLabel(one.ref.label)
        } else {
            Menu { ForEach(links) { l in Button(l.ref.label) { openURL(l.url) } } } label: { face }.buttonStyle(.plain)
                .accessibilityLabel(links.map(\.ref.label).joined(separator: ", "))
        }
    }
    /// The state as a word, so colour never says it alone; then what it does and where.
    private var under: AttributedString {
        var lead = AttributedString(word)
        if tone == "bad" { lead.foregroundColor = Kit.bad }
        let rest = [detail, place, stacked ? time : ""].filter { !$0.isEmpty }.joined(separator: " · ")
        return lead + AttributedString(word.isEmpty || rest.isEmpty ? rest : " · " + rest)
    }
    @ViewBuilder private var mark: some View {
        if tone == "run" { RunningMark() }
        else if !symbol.isEmpty { Image(systemName: symbol).font(.system(size: 15, weight: .medium)).foregroundStyle(KitStatus(tone: tone).color) }
        else if unread { Circle().fill(Kit.accent).frame(width: 9, height: 9) }
        else { Circle().strokeBorder(Kit.hairline, lineWidth: 1.5).frame(width: 9, height: 9) }
    }
}
extension InboxLine {
    init(r: DSecRow, chosen: Bool, press: @escaping (DSecAction) -> Void, open: @escaping () -> Void) {
        let snoozed = !r.wake.isEmpty
        let pill = snoozed ? nil : r.pill
        var place = [r.project]
        if r.kind == "swarm" && r.members > 0 { place.append(r.working > 0 ? "\(r.working)/\(r.members)" : "\(r.members)") }
        if let m = r.mark { place.append(dAway(m.short, m.away)) }
        let wait = [r.waitTag, r.waitWhen].filter { !$0.isEmpty }.map { Tr.t($0) }.joined(separator: " · ")
        self.init(title: r.title, word: snoozed ? Tr.t("Snoozed") : !wait.isEmpty ? wait : pill?.tone == "run" ? "" : pill.map { Tr.t($0.label) } ?? "",
                  tone: snoozed ? "" : r.waitOver ? "bad" : pill?.tone ?? "", place: place.filter { !$0.isEmpty }.joined(separator: " · "),
                  time: snoozed ? Tr.mobile_snooze_wakes(time: r.ago) : r.ago, symbol: snoozed || r.kind == "wait" ? "clock" : r.glyph.isEmpty ? "" : dGlyphSymbol(r.glyph),
                  unread: r.unread, pinned: r.pinned, detail: [r.detail, r.next].first { !$0.isEmpty } ?? "", refs: r.refs, actions: r.actions, faded: r.off || r.faded, chosen: chosen, press: press, open: open)
    }
}

// What the other paired computers want and do.
private extension Overview {
    func asks(beyond hub: String) -> [AskAt] { asks.filter { $0.hub != hub } }
    func working(beyond hub: String) -> [RowAt] { working.filter { $0.hub != hub } }
}
private struct AwayLine: View {
    let client: DataClient
    let a: Overview.RowAt
    let stop: (Ending) -> Void
    var body: some View {
        let visible = SurfaceCenter.shared.overview.homeRun(a, streamer: client.streamer,
                                                     hiddenTitle: Tr.k("surface.hidden.thread"), running: Tr.t("Running"))
        InboxLine(title: visible.row.title, word: "", tone: "run", place: [visible.hubName, visible.row.owner].filter { !$0.isEmpty }.joined(separator: " · "), time: "", detail: visible.row.doing, chosen: false) {
            client.openPush(thread: a.row.thread, ask: "", hub: a.hub)
        }
        .accessibilityIdentifier("home.away." + a.id)
        .contextMenu { Button(Tr.t("Stop"), systemImage: "stop.circle", role: .destructive) { stop(Ending(hub: a.hub, thread: a.row.thread, title: visible.row.title)) } }
    }
}

/// A running thread whose Stop was pressed, with the computer it runs on.
private struct Ending { var hub: String; var thread: String; var title: String }
/// Asked first: the work in progress is lost.
private struct StopAsk: ViewModifier {
    @Binding var ending: Ending?
    func body(content: Content) -> some View {
        content.confirmationDialog(Tr.surface_car_stop_ask(title: SurfaceCenter.shared.overview.streamer ? Tr.k("surface.hidden.thread") : streamed(ending?.title ?? "")), isPresented: Binding(get: { ending != nil }, set: { if !$0 { ending = nil } }), titleVisibility: .visible, presenting: ending) { r in
            Button(Tr.t("Stop"), role: .destructive) { Task { await SurfaceCenter.shared.stop(r.hub, thread: r.thread) } }.accessibilityIdentifier("home.stop.confirm")
            Button(Tr.k("surface.stop.keep"), role: .cancel) {}
        }
    }
}

/// Work going on: a dot with a slow ring. Still under Reduce Motion.
private struct RunningMark: View {
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var out = false
    var body: some View {
        ZStack {
            Circle().stroke(Kit.accent, lineWidth: 1.5).frame(width: 9, height: 9).scaleEffect(out ? 2 : 1).opacity(out ? 0 : 0.7)
            Circle().fill(Kit.accent).frame(width: 9, height: 9)
        }
        .frame(width: 22, height: 22) // (the ring at its widest, so a list row's edge does not cut it)
        .onAppear { if !still { withAnimation(.easeOut(duration: 1.6).repeatForever(autoreverses: false)) { out = true } } }
        .accessibilityLabel(Tr.t("Working"))
    }
}

// MARK: the open half of an unfolded Duo

/// Before a thread is open beside the list: the state of the work, the requests in full as wide as they read well,
/// then what runs and what was answered last. It is never blank: with nothing to show it says so. New and Bub are in the sidebar's bar or the rail; where neither shows them, they are here.
struct HomeInboxDetail: View {
    @Bindable var client: DataClient
    let bub: DBot?
    let door: HomeDoor
    let newThread: () -> Void
    @State private var center = SurfaceCenter.shared
    @State private var shown = 12
    @State private var ending: Ending?
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    /// Nothing beside this page offers New and Bub: no rail, and the sidebar is away or shows search results. They stand here then, and only then.
    private var alone: Bool { deck?.railShown != true && !(deck?.sidebarShown == true && deck?.sidebarShowsInbox == true) }
    /// The half beside this one lists what runs and the rest.
    private var listed: Bool { deck?.sidebarShown == true && deck?.sidebarListsRuns == true }
    var body: some View {
        let feed = HomeFeed(client: client), away = center.overview.working(beyond: client.usingKey)
        let needs = InboxNeed.all(client, feed, center.overview)
        ScrollView {
            VStack(alignment: .leading, spacing: Kit.Space.large) {
                VStack(alignment: .leading, spacing: Kit.Space.medium) {
                    InboxTitle(count: InboxCount(client, feed, center.overview), small: false)
                    if alone { ViewThatFits(in: .horizontal) { HStack(spacing: Kit.Space.small) { starts }; VStack(alignment: .leading, spacing: Kit.Space.small) { starts } } }
                }
                requests(needs)
                if !listed && (!feed.running.isEmpty || !away.isEmpty) {
                    VStack(alignment: .leading, spacing: 0) {
                        InboxHead(title: Tr.t("Running"), count: feed.running.count + away.count)
                        VStack(spacing: 0) {
                            ForEach(feed.running) { r in
                                InboxLine(r: r, chosen: false, press: { a in Task { await client.rowAct(a.action, a.value) } }) { open(r) }
                                    .threadMenu(r, client, door, stop: r.swarmRoom == nil && !r.off ? { ending = Ending(hub: client.usingKey, thread: r.id, title: r.title) } : nil)
                                    .inboxCell(last: away.isEmpty && r.id == feed.running.last?.id)
                            }
                            ForEach(away) { a in AwayLine(client: client, a: a) { ending = $0 }.inboxCell(last: a.id == away.last?.id) }
                        }.inboxCard()
                    }
                }
                // With few requests the page has room for what was answered last
                if !feed.recent.isEmpty && (!listed || needs.count < 4) {
                    VStack(alignment: .leading, spacing: 0) {
                        InboxHead(title: Tr.t("Recent"), count: feed.recent.count)
                        LazyVStack(spacing: 0) {
                            ForEach(feed.recent.prefix(shown)) { t in
                                InboxLine(title: t.title, word: "", tone: "", place: client.projects.first { $0.id == t.project }?.title ?? "", time: dAgo(t.updatedAt), unread: feed.unreadIDs.contains(t.id), chosen: false) { door.thread(t.id) }
                                    .inboxCell(last: feed.recent.count <= shown && t.id == feed.recent.last?.id)
                            }
                            if feed.recent.count > shown {
                                Button(Tr.gpui_mgmt_checks_more(n: feed.recent.count - shown)) { shown = feed.recent.count }.buttonStyle(.kitPlain).frame(maxWidth: .infinity, alignment: .leading)
                                    .inboxCell(last: true).accessibilityIdentifier("home.detail.more")
                            }
                        }.inboxCard()
                    }
                }
            }.padding(Kit.Space.gutter)
        }
        .background(Kit.ground).modifier(StopAsk(ending: $ending)).accessibilityIdentifier("home.inbox.detail")
    }
    @ViewBuilder private var starts: some View {
        Button(action: newThread) { Label(Tr.t("New thread"), systemImage: "plus") }.buttonStyle(.kitFilled).accessibilityIdentifier("duo.welcome.new")
        if let b = bub { Button(Tr.t("Talk to Bub")) { door.thread(b.thread) }.buttonStyle(.kitTinted).accessibilityIdentifier("duo.welcome.bub") }
    }
    @ViewBuilder private func requests(_ needs: [InboxNeed]) -> some View {
        if let prompt = client.secondPrompt?.card { DataSecondPromptCard(client: client, card: prompt).inboxCard() }
        ForEach(client.memoryCards) { DataMemoryConflictCard(client: client, card: $0).inboxCard() }
        // In the hub's order, questions among the approvals: what the title counts is all here
        if !needs.isEmpty {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 300), spacing: Kit.Space.medium, alignment: .top)], alignment: .leading, spacing: Kit.Space.medium) {
                ForEach(needs) { n in
                    if case .row(let r, _) = n { InboxNeedCard(client: client, need: n, door: door).threadMenu(r, client, door) }
                    else { InboxNeedCard(client: client, need: n, door: door) }
                }
            }
        }
        if let s = client.sections.first(where: { $0.id == "needs" }), s.more > 0 || s.headAction != nil { InboxNeedsTail(client: client, s: s, more: true) }
    }
    private func open(_ r: DSecRow) {
        door.open(r)
    }
}

// MARK: row dressing

private extension View {
    /// On the ground, as wide as the cards: the title, the switch, a card of its own.
    func inboxRow(side: CGFloat = 0, top: CGFloat = 0, bottom: CGFloat = 0) -> some View {
        listRowInsets(EdgeInsets(top: top, leading: side, bottom: bottom, trailing: side)).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
    /// A list's head, in line with the words in its rows
    func inboxHead() -> some View { listRowInsets(EdgeInsets(top: 0, leading: Kit.Space.gutter, bottom: 0, trailing: Kit.Space.gutter)) }
    func inboxCard() -> some View { kitCard(padding: 0) }
    /// A row of a card on a page that is no List, with the line under it
    func inboxCell(last: Bool) -> some View {
        padding(.horizontal, Kit.Space.gutter)
            .overlay(alignment: .bottom) { if !last { Rectangle().fill(Kit.hairline).frame(height: 0.5).padding(.leading, Kit.Space.gutter + 28) } }
    }
    /// A thread row's swipes and its long press, with its project first: the name is no small target inside the row any more.
    func threadPress(_ r: DSecRow, _ client: DataClient, _ door: HomeDoor, stop: (() -> Void)? = nil) -> some View {
        rowSwipes(r, client).threadMenu(r, client, door, stop: stop)
    }
    /// The long press alone, for a page that is no List and so has no swipes.
    func threadMenu(_ r: DSecRow, _ client: DataClient, _ door: HomeDoor, stop: (() -> Void)? = nil) -> some View {
        contextMenu {
            if !r.projectKey.isEmpty { Button(streamed(r.project), systemImage: "folder") { door.project(r.projectKey, r.project) } }
            DSectionThreadMenu(r: r, client: client)
            if let stop { Button(Tr.t("Stop"), systemImage: "stop.circle", role: .destructive, action: stop).accessibilityIdentifier("home.stop." + r.id) }
        }
    }
}
