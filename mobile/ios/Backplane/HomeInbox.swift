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
    /// Requests shown whole; the rest are rows until asked for.
    static let whole = 2
    static let running = 5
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
    @Environment(\.dynamicTypeSize) private var size

    private var current: HomeScope { HomeScope(rawValue: scope) ?? .now }
    private var scopes: [HomeScope] {
        let hub = client.sideTabs.compactMap { HomeScope(rawValue: $0.id) }
        return hub + HomeScope.allCases.filter { !hub.contains($0) }
    }

    var body: some View {
        let feed = HomeFeed(client: client)
        List {
            top()
            if current == .now { InboxTitle(count: InboxCount(client, feed, center.overview), small: beside).inboxRow() }
            picker.inboxRow(top: 2, bottom: 10)
            switch current {
            case .now: now(feed)
            case .projects: projects()
            case .crew:
                Button(action: newBot) { Label(Tr.t("New bot"), systemImage: "plus") }.buttonStyle(.kitTinted).inboxRow(bottom: Kit.Space.small).accessibilityIdentifier("data.crew.switch.new")
                crew()
            }
            Color.clear.frame(height: 8).inboxRow()
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 1)
        .background(Kit.ground)
        .refreshable { await client.refresh() }
        .modifier(StopAsk(ending: $ending))
        .accessibilityIdentifier("data.home.panes")
        .safeAreaInset(edge: .bottom, spacing: 0) { if !barAtSide { bar } }
    }

    private var picker: some View {
        KitSwitch(label: Tr.t("Tabs"), items: scopes.map { ($0.rawValue, title($0)) }, chosen: $scope, id: "home.scope")
    }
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
    /// The request a row stands for, when the hub sent its words: it can be answered here.
    private func ask(_ thread: String) -> Overview.AskAt? {
        center.overview.asks.first { $0.hub == client.usingKey && $0.ask.thread == thread }
    }
    /// Requests on the other paired hubs, which this hub's lists do not hold.
    private var elsewhere: [Overview.AskAt] { center.overview.asks(beyond: client.usingKey) }

    @ViewBuilder private func now(_ feed: HomeFeed) -> some View {
        needs(feed)
        if focusOn { DataFocusHomeEntry(client: client, onOpen: door.focus).inboxRow(side: 0) }
        running(feed.running)
        ForEach(rest) { s in rows(of: s) }
    }

    @ViewBuilder private func needs(_ feed: HomeFeed) -> some View {
        let shown = beside ? 0 : InboxLook.whole
        if let prompt = client.secondPrompt?.card { DataSecondPromptCard(client: client, card: prompt).inboxCard().inboxRow() }
        ForEach(client.memoryCards) { DataMemoryConflictCard(client: client, card: $0).inboxCard().inboxRow() }
        ForEach(Array(feed.needs.enumerated()), id: \.element.id) { i, r in
            if let room = r.swarmRoom, let n = r.need {
                DataSwarmNeedRow(client: client, r: r, need: n, room: room, openRoom: { door.swarm(room, r.title) }, openThread: door.thread)
                    .inboxCard().inboxRow()
            } else if i < shown || allNeeds {
                NeedCard(r: r, ask: ask(r.id)) { open(r) }.inboxRow().threadPress(r, client, door)
            } else {
                line(r)
            }
        }
        if !allNeeds && !beside && feed.needs.count > shown { more(feed.needs.count - shown, id: "home.needs.more") { allNeeds = true } }
        if let s = section("needs") {
            if s.more > 0 && !s.toggle.isEmpty { more(s.more, id: "home.more.needs") { client.toggleSection(s.toggle) } }
            if let a = s.headAction, !a.label.isEmpty { Button(streamed(Tr.t(a.label))) { act(a) }.buttonStyle(.kitPlain).inboxRow() }
        }
        ForEach(feed.waitingBots) { b in
            InboxLine(title: b.name, word: Tr.t("Needs you"), tone: "bad", place: "", time: "", chosen: b.thread == selected) { door.thread(b.thread) }.inboxRow()
        }
        ForEach(elsewhere) { a in
            AwayCard(a: a).inboxRow()
        }
    }

    /// What runs on the other paired computers, as far as they answered.
    private var away: [Overview.RowAt] { center.overview.working(beyond: client.usingKey) }

    @ViewBuilder private func running(_ all: [DSecRow]) -> some View {
        let s = section("running")
        if !all.isEmpty || (s?.count ?? 0) > 0 || !away.isEmpty {
            InboxHead(title: Tr.t("Running"), count: max(all.count, s?.count ?? 0) + away.count, open: s?.fold == true ? s?.open : nil, act: s?.headAction,
                      toggle: { if let s { client.toggleSection(s.toggle) } }, press: act).inboxRow().accessibilityIdentifier("data.section.running")
            ForEach(allRunning ? all : Array(all.prefix(InboxLook.running))) { line($0) }
            if !allRunning && all.count > InboxLook.running { more(all.count - InboxLook.running, id: "home.running.more") { allRunning = true } }
            if let s, s.more > 0, !s.toggle.isEmpty, allRunning || all.count <= InboxLook.running { more(s.more, id: "home.more.running") { client.toggleSection(s.toggle) } }
            ForEach(away) { a in AwayLine(client: client, a: a) { ending = $0 }.inboxRow() }
        }
    }

    /// The hub's other lists on this tab, in its order.
    private var rest: [DSection] {
        client.sections.filter { Home.tab(section: $0.id, kind: $0.kind, tab: $0.tab) == .inbox && $0.id != "needs" && $0.id != "running" }
    }

    @ViewBuilder private func rows(of s: DSection) -> some View {
        if s.kind == "note" {
            DataNoteSection(s: s, onHeadAct: act).inboxRow(side: 0)
        } else {
            InboxHead(title: SidebarText.section(s.title, id: s.id), count: s.count, open: s.fold ? s.open : nil, act: s.headAction, toggle: { client.toggleSection(s.toggle) }, press: act)
                .inboxRow().accessibilityIdentifier("data.section." + s.id)
            ForEach(s.rows) { r in
                if s.kind == "agenda" {
                    InboxLine(title: r.title, word: Tr.t(r.status), tone: "", place: r.project, time: r.when, symbol: r.kind == "reminder" ? "bell" : "checklist", chosen: false) { open(r) }
                        .disabled(r.nav.isEmpty).inboxRow()
                } else if s.kind == "waiting" && (r.kind == "project" || !r.key.isEmpty) {
                    InboxLine(r: r, chosen: selected == "@project:" + r.key, press: act) { door.project(r.key, r.title) }
                        .inboxRow().accessibilityIdentifier("data.section.waiting." + r.key)
                        .contextMenu { if !r.menu.isEmpty { projectMenu(r) } }
                        .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                            if !r.wake.isEmpty { Button { Task { await client.rowAct("project-wait", r.wake) } } label: { Label(Tr.t("Resume"), systemImage: "play") }.tint(Kit.accentFill) }
                        }
                } else { line(r) }
            }
            if s.more > 0 && !s.toggle.isEmpty { more(s.more, id: "home.more." + s.id) { client.toggleSection(s.toggle) } }
        }
    }
    private func act(_ a: DSecAction) { Task { await client.rowAct(a.action, a.value) } }

    private func line(_ r: DSecRow) -> some View {
        InboxLine(r: r, chosen: !selected.isEmpty && (r.nav == selected || r.swarmRoom == selected), press: act) { open(r) }
            .inboxRow().threadPress(r, client, door, stop: r.pill?.tone == "run" && r.swarmRoom == nil && !r.off ? { ending = Ending(hub: client.usingKey, thread: r.id, title: r.title) } : nil).accessibilityIdentifier("data.section.thread." + r.id)
    }
    private func open(_ r: DSecRow) {
        if r.off { return }
        if let room = r.swarmRoom { door.swarm(room, r.title) }
        else if r.nav.hasPrefix("@room:") { door.swarm(String(r.nav.dropFirst(6)), r.title) }
        else if r.kind == "wait" || r.kind == "project" { if let k = [r.projectKey, r.key].first(where: { !$0.isEmpty }) { door.project(k, r.title) } }
        else if !r.nav.isEmpty { door.thread(r.nav) }
    }
    private func more(_ n: Int, id: String, _ show: @escaping () -> Void) -> some View {
        Button { withAnimation(UIAccessibility.isReduceMotionEnabled ? nil : Kit.Motion.move) { show() } } label: {
            Text(Tr.gpui_mgmt_checks_more(n: n)).font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.accent)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain).inboxRow().accessibilityIdentifier(id)
    }

    // MARK: the bar under the thumb

    /// With the word Search where it fits; three symbols in the narrow sidebar of three columns.
    private var bar: some View {
        ViewThatFits(in: .horizontal) { barRow(words: true); barRow(words: false) }
            .buttonStyle(.plain).dChromeCap().padding(.vertical, Kit.Space.small)
            .background { LinearGradient(colors: [Kit.ground.opacity(0), Kit.ground], startPoint: .top, endPoint: .center).ignoresSafeArea(edges: .bottom) }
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
            Menu { newMenu() } label: {
                Image(systemName: "plus").font(.title3.weight(.semibold)).foregroundStyle(Kit.onAccent)
                    .frame(width: side, height: side).background(Kit.accentFill, in: Circle()).contentShape(Circle())
            }
            .accessibilityLabel(Tr.t("New")).accessibilityIdentifier("data.new")
        }
        .padding(.horizontal, words ? Kit.Space.gutter : Kit.Space.small)
    }
}

// MARK: pieces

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
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(count.needs > 0 ? Tr.surface_needs_count(n: count.needs) : count.running > 0 ? Tr.k("surface.needs.none") : Tr.t("All clear"))
                .font(small ? Kit.TypeRole.title : Kit.TypeRole.screen).foregroundStyle(Kit.ink).contentTransition(.numericText())
            Text(count.running > 0 ? Tr.ios_sections_running(n: count.running) : Tr.k("surface.threads.none"))
                .font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.top, 4)
        .accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader).accessibilityIdentifier("home.title")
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
        .padding(.top, 10).dChromeCap()
    }
    private var words: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(title).font(Kit.TypeRole.title).foregroundStyle(Kit.ink).lineLimit(1)
            Text(verbatim: "\(count)").font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
        }.accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
    }
}

/// One thing that waits on the person: whose, what it asks, and the answer.
private struct NeedCard: View {
    let r: DSecRow
    let ask: Overview.AskAt?
    let open: () -> Void
    private var place: String { [r.project, r.mark.map { dAway($0.short, $0.away) } ?? ""].filter { !$0.isEmpty }.joined(separator: " · ") }
    private var words: String { [ask?.ask.quick ?? "", ask?.ask.text ?? "", r.detail, r.next].first { !$0.isEmpty } ?? "" }
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        if let p = r.pill { Label(Tr.t(p.label), systemImage: p.symbol).labelStyle(.titleAndIcon).font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(KitStatus(tone: p.tone).color).fixedSize() }
                        Text(place).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(1)
                        Spacer(minLength: 4)
                        Text(r.ago).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(1).fixedSize()
                    }.dChromeCap()
                    Text(r.title).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).lineLimit(3)
                    if !words.isEmpty {
                        if ask?.ask.approval == true {
                            Text(words).dmono(13).foregroundStyle(Kit.secondary).lineLimit(4)
                                .padding(10).frame(maxWidth: .infinity, alignment: .leading).background(Kit.ground, in: RoundedRectangle(cornerRadius: Kit.Corner.inner))
                        } else { Text(words).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(4) }
                    }
                }
                .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("data.section.thread." + r.id)
            if let ask { AskButtons(a: ask) }
        }
        .padding(Kit.Space.gutter).inboxCard().opacity(r.off ? 0.55 : 1)
        .accessibilityElement(children: .contain).accessibilityIdentifier("home.need." + r.id)
    }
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

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button(action: open) {
                HStack(alignment: .top, spacing: 12) {
                    mark.frame(width: 20, height: 22)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text(title).font(unread || tone == "bad" ? Kit.TypeRole.rowStrong : Kit.TypeRole.row).foregroundStyle(Kit.ink).lineLimit(size.isAccessibilitySize ? 4 : 2)
                            if pinned { Image(systemName: "pin.fill").font(.system(size: 10)).foregroundStyle(Kit.secondary).accessibilityLabel(Tr.t("Pinned")) }
                        }
                        if !under.isEmpty { Text(under).font(Kit.TypeRole.meta).foregroundStyle(tone == "bad" ? Kit.bad : Kit.secondary).lineLimit(size.isAccessibilitySize ? 3 : 1) }
                    }
                    Spacer(minLength: 4)
                    if !size.isAccessibilitySize { Text(time).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary).lineLimit(1).fixedSize().dChromeCap() }
                }
                .multilineTextAlignment(.leading).padding(.vertical, 8).frame(maxWidth: .infinity, minHeight: 48, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if !refs.isEmpty || !actions.isEmpty {
                FlowRow(spacing: 8) {
                    ForEach(refs.prefix(3)) { ref in
                        if let u = URL(string: ref.url), !ref.url.isEmpty { Button(ref.label) { openURL(u) }.buttonStyle(.kitPlain) }
                        else if !ref.label.isEmpty { Text(ref.label).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
                    }
                    ForEach(Array(actions.enumerated()), id: \.element.id) { i, a in Button(streamed(Tr.t(a.label))) { press(a) }.buttonStyle(.kitTinted) }
                }.padding(.leading, 32).padding(.bottom, 8)
            }
        }
        .opacity(faded ? 0.55 : 1)
        .background { if chosen { RoundedRectangle(cornerRadius: Kit.Corner.inner).fill(Kit.well).padding(.horizontal, -8) } }
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
    /// The state as a word, so colour never says it alone; then what it does and where.
    private var under: String { [word, detail, place, size.isAccessibilitySize ? time : ""].filter { !$0.isEmpty }.joined(separator: " · ") }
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

// What the other paired computers want and do. The list and the open half of a Duo both draw these, so their counts agree.
private extension Overview {
    func asks(beyond hub: String) -> [AskAt] { asks.filter { $0.hub != hub } }
    func working(beyond hub: String) -> [RowAt] { working.filter { $0.hub != hub } }
}
private struct AwayCard: View {
    let a: Overview.AskAt
    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) { AskText(a: a, lines: 3); AskButtons(a: a) }
            .padding(Kit.Space.gutter).frame(maxWidth: .infinity, alignment: .leading).inboxCard()
    }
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
        .onAppear { if !still { withAnimation(.easeOut(duration: 1.6).repeatForever(autoreverses: false)) { out = true } } }
        .accessibilityLabel(Tr.t("Working"))
    }
}

// MARK: the open half of an unfolded Duo

/// Before a thread is open beside the list: the state of the work, a new thread and Bub one press away, the requests in full as wide as they read well,
/// then what runs and what was answered last. It is never blank: with nothing to show it says so, above the same two buttons.
struct HomeInboxDetail: View {
    @Bindable var client: DataClient
    let bub: DBot?
    let door: HomeDoor
    let newThread: () -> Void
    @State private var center = SurfaceCenter.shared
    @State private var shown = 12
    @State private var ending: Ending?
    var body: some View {
        let feed = HomeFeed(client: client), away = center.overview.working(beyond: client.usingKey)
        ScrollView {
            VStack(alignment: .leading, spacing: Kit.Space.large) {
                VStack(alignment: .leading, spacing: Kit.Space.medium) {
                    InboxTitle(count: InboxCount(client, feed, center.overview), small: false)
                    ViewThatFits(in: .horizontal) { HStack(spacing: Kit.Space.small) { starts }; VStack(alignment: .leading, spacing: Kit.Space.small) { starts } }
                }
                requests(feed)
                if !feed.running.isEmpty || !away.isEmpty {
                    VStack(alignment: .leading, spacing: 0) {
                        InboxHead(title: Tr.t("Running"), count: feed.running.count + away.count)
                        ForEach(feed.running) { r in
                            InboxLine(r: r, chosen: false, press: { a in Task { await client.rowAct(a.action, a.value) } }) { open(r) }
                                .threadMenu(r, client, door, stop: r.swarmRoom == nil && !r.off ? { ending = Ending(hub: client.usingKey, thread: r.id, title: r.title) } : nil)
                        }
                        ForEach(away) { a in AwayLine(client: client, a: a) { ending = $0 } }
                    }
                }
                if !feed.recent.isEmpty {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        InboxHead(title: Tr.t("Recent"), count: feed.recent.count)
                        ForEach(feed.recent.prefix(shown)) { t in
                            InboxLine(title: t.title, word: "", tone: "", place: client.projects.first { $0.id == t.project }?.title ?? "", time: dAgo(t.updatedAt), unread: feed.unreadIDs.contains(t.id), chosen: false) { door.thread(t.id) }
                        }
                        if feed.recent.count > shown {
                            Button(Tr.gpui_mgmt_checks_more(n: feed.recent.count - shown)) { shown = feed.recent.count }.buttonStyle(.kitPlain).accessibilityIdentifier("home.detail.more")
                        }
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
    @ViewBuilder private func requests(_ feed: HomeFeed) -> some View {
        let elsewhere = center.overview.asks(beyond: client.usingKey)
        if let prompt = client.secondPrompt?.card { DataSecondPromptCard(client: client, card: prompt).inboxCard() }
        ForEach(client.memoryCards) { DataMemoryConflictCard(client: client, card: $0).inboxCard() }
        if !feed.needs.isEmpty || !elsewhere.isEmpty {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 300), spacing: Kit.Space.medium, alignment: .top)], alignment: .leading, spacing: 0) {
                ForEach(feed.needs) { r in
                    if let room = r.swarmRoom, let n = r.need {
                        DataSwarmNeedRow(client: client, r: r, need: n, room: room, openRoom: { open(r) }, openThread: door.thread).inboxCard()
                    } else {
                        NeedCard(r: r, ask: center.overview.asks.first { $0.hub == client.usingKey && $0.ask.thread == r.id }) { open(r) }
                    }
                }
                ForEach(elsewhere) { AwayCard(a: $0) }
            }
        }
        ForEach(feed.waitingBots) { b in
            InboxLine(title: b.name, word: Tr.t("Needs you"), tone: "bad", place: "", time: "", chosen: false) { door.thread(b.thread) }
        }
    }
    private func open(_ r: DSecRow) {
        if let room = r.swarmRoom { door.swarm(room, r.title) } else if !r.off, !r.nav.isEmpty { door.thread(r.nav) }
    }
}

// MARK: row dressing

private extension View {
    func inboxRow(side: CGFloat = Kit.Space.gutter, top: CGFloat = 0, bottom: CGFloat = 0) -> some View {
        listRowInsets(EdgeInsets(top: top, leading: side, bottom: bottom, trailing: side)).listRowSeparator(.hidden).listRowBackground(Kit.ground)
    }
    func inboxCard() -> some View {
        background(Kit.card, in: RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous)).padding(.bottom, 10)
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
