import SwiftUI
import PhotosUI
import UniformTypeIdentifiers

// Swarms on the phone (docs/SWARM.md, Client data and UI; feature `swarm`): a project's row for each live swarm, the swarm's screen (compact status bar,
// collapsible member strip, the board as one feed, a single-row composer) and the New swarm / Add member / Overview sheets. What to show is the hub's;
// the few choices made here are SwarmModel.swift's pure functions, styled with Wing 1's DesignKit (`Kit`).

/// A member's or a post's colour, as the hub gives it ("#rrggbb").
private func dSwarmColor(_ css: String) -> Color { Color(css: css) ?? Kit.tertiary }

/// A member's state as a KitStatus (symbol + colour, never colour alone).
private func dMemberStatus(_ state: String) -> KitStatus {
    switch state {
    case "working": .running
    case "waiting": .needs
    case "failed": .failed
    case "reconnecting", "offline", "connecting": .waiting
    case "done": .done
    default: .idle
    }
}

/// A swarm's overall state as a KitStatus.
private func dSwarmStatus(_ state: String) -> KitStatus {
    switch state {
    case "active", "": .running
    case "paused": .waiting
    case "done": .done
    default: .idle
    }
}

/// Semantic tint for a swarm post tag pill (soft fill, no wireframe border).
private func dTagColors(_ tag: String) -> (fg: Color, bg: Color) {
    switch Swarm.tagTone(tag) {
    case .claim: (Kit.accent, Kit.accent.opacity(0.14))
    case .done: (Kit.good, Kit.good.opacity(0.14))
    case .critique: (Kit.warn, Kit.warn.opacity(0.16))
    case .idea, .question, .plain: (Kit.secondary, Kit.well)
    }
}

/// The badge of a member that runs on another machine (`@Desk`), after its name on its chip, its posts and its claims; nothing for a member here.
/// `off`: its machine does not answer.
private struct DSwarmMachineBadge: View {
    let machine: String
    var off = false
    var body: some View {
        if let b = Swarm.badge(machine) {
            Text(streamed(b))
                .dmono(10)
                .foregroundStyle(off ? Kit.warn : Kit.secondary)
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(off ? Kit.warn.opacity(0.16) : Kit.well, in: Capsule())
                .accessibilityIdentifier("data.swarm.machine." + machine)
        }
    }
}

/// One swarm on its project's list: its name, state and member count.
struct DataSwarmRow: View {
    let row: DSwarmRow
    let open: () -> Void
    var body: some View {
        Button(action: open) {
            KitRow(
                title: row.name,
                strong: row.state == "paused",
                trailing: Tr.ios_swarm_members(n: row.members),
                titleLines: 2
            ) {
                Image(systemName: "circle.hexagongrid")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(row.state == "paused" ? Kit.warn : Kit.accent)
                    .frame(width: 20)
            } detail: {
                HStack(spacing: Kit.Space.small) {
                    KitStatusLabel(status: dSwarmStatus(row.state), word: Tr.t(row.state))
                    if !row.spans.isEmpty {
                        Text(verbatim: "·")
                            .foregroundStyle(Kit.tertiary)
                        Text(streamed(row.spans))
                            .dmono(11)
                            .foregroundStyle(Kit.tertiary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .accessibilityIdentifier("data.swarm.row.spans." + row.id)
                    }
                }
            }
            .padding(.leading, 26)
            .padding(.trailing, Kit.Space.medium)
        }
        .buttonStyle(KitRowPress())
        .dataRow()
        .accessibilityIdentifier("data.swarm.row." + row.id)
    }
}

/// The swarm's screen: slim opaque header on folded Duo, ONE compact status/roster row (tap for goal, members & controls), the board feed, and a single-row composer.
struct DataSwarmView: View {
    let client: DataClient
    let route: DSwarmRoute
    var onOpenProject: ((DProjectRoute) -> Void)? = nil
    @Environment(\.barEdge) private var barEdge
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    @State private var board = DSwarmBoard()
    @State private var firstRead = SwarmFirstRead()
    @State private var error = ""
    @State private var busy = false
    @State private var stopping = false
    @State private var adding = false
    @State private var detailsOpen = false
    @State private var typing = false
    @State private var removing: DSwarmMember?
    @State private var actionTick = 0
    private var state: String { board.room.state.isEmpty ? "active" : board.room.state }
    private var projectRoute: DProjectRoute? { client.projectRoute(board.room.project) }
    private var activeCount: Int { Swarm.activeMemberCount(board.members) }
    private var workingCount: Int { Swarm.workingMemberCount(board.members) }
    private var barAtSide: Bool { barEdge != nil }
    private var ownTitle: Bool { barAtSide && !(typing && deck?.landscape == true) }
    private var foldStatus: Bool { Swarm.foldStatusIntoTitle(barAtSide: barAtSide, typing: typing, accessibility: dynamicTypeSize.isAccessibilitySize) }
    private var titleHeight: CGFloat { foldStatus ? Kit.touch : (typing && !dynamicTypeSize.isAccessibilitySize ? 30 : Kit.touch) }
    private var displayTitle: String { board.room.name.isEmpty ? route.name : board.room.name }

    private var swarmContent: some View {
        VStack(spacing: 0) {
            if ownTitle {
                HStack(spacing: Kit.Space.small) {
                    if foldStatus {
                        let stateText = board.room.reason.isEmpty ? Tr.t(state) : Tr.t(state) + " · " + Tr.t(board.room.reason)
                        let unreachable = Swarm.unreachableMemberCount(board.members)
                        Button { detailsOpen = true } label: {
                            HStack(spacing: Kit.Space.small) {
                                Text(displayTitle)
                                    .font(Kit.TypeRole.section)
                                    .foregroundStyle(Kit.ink)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                KitStatusLabel(status: dSwarmStatus(state), word: stateText, showsWord: false)
                                    .accessibilityIdentifier("data.swarm.state")
                                if unreachable > 0 {
                                    Image(systemName: "exclamationmark.triangle.fill")
                                        .font(.caption2)
                                        .foregroundStyle(Kit.warn)
                                        .accessibilityIdentifier("data.swarm.unreachable")
                                }
                                Spacer(minLength: 0)
                                Image(systemName: "chevron.right")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(Kit.tertiary)
                            }
                            .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    } else {
                        Text(displayTitle)
                            .font(Kit.TypeRole.section)
                            .foregroundStyle(Kit.ink)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if !typing, let r = projectRoute, let open = onOpenProject {
                        Button { open(r) } label: {
                            Image(systemName: "folder")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(Kit.accent)
                                .frame(width: Kit.touch, height: Kit.touch)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(streamed(Tr.t("Open project home") + ": " + r.title))
                        .accessibilityIdentifier("data.swarm.project")
                    }
                    if client.streamer { StreamerBadge(compact: true) }
                }
                .padding(.horizontal, Kit.Space.gutter)
                .frame(minHeight: titleHeight)
                .background(Kit.ground.ignoresSafeArea(edges: .top))
                .dChromeCap()
            }
            if !foldStatus { statusBar }
            if let sync = board.room.sync, Swarm.showSyncInline(sync, keyboardUp: typing) {
                syncStrip(sync)
            }
            if !error.isEmpty {
                Text(Tr.t(error))
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.bad)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Kit.Space.gutter)
                    .padding(.vertical, Kit.Space.tight)
            }
            Rectangle().fill(Kit.hairline).frame(height: 0.5)
            feed
            if !Swarm.ended(state) {
                composer.layoutPriority(1)
            }
        }
        .background(Kit.ground)
    }

    var body: some View {
        Group {
            if barAtSide {
                swarmContent
                    .navigationBarTitleDisplayMode(.inline)
                    .navigationBarBackButtonHidden(BarLeading.first(deck))
                    .toolbarBackground(Kit.ground, for: .navigationBar)
                    .toolbarBackground(.visible, for: .navigationBar)
                    .toolbar {
                        BarLeading(deck: deck)
                        ToolbarItem(placement: .topBarTrailing) {
                            DChatTermButton(client: client, chat: ChatTerm.key(room: route.id), title: route.name)
                        }
                        ToolbarItem(placement: .topBarTrailing) {
                            swarmMenu
                        }
                    }
            } else {
                swarmContent
                    .dataBar(
                        displayTitle,
                        subtitle: projectRoute?.title,
                        onSubtitleTap: projectRoute.flatMap { r in onOpenProject.map { open in { open(r) } } },
                        subtitleId: "data.swarm.project"
                    )
                    .toolbar {
                        ToolbarItem(placement: .topBarTrailing) {
                            HStack(spacing: 0) {
                                DChatTermButton(client: client, chat: ChatTerm.key(room: route.id), title: route.name)
                                swarmMenu
                            }
                        }.dflat()
                    }
            }
        }
        .kitAnimation(Kit.Motion.quick, value: typing)
        .kitHaptic(.pick, trigger: actionTick)
        // the swarm's room has its own shell (`room:<id>`, in the swarm's project folder): Run in terminal and the bar's Terminal
        .environment(\.runInTerminal, dRunIn(client, chat: ChatTerm.key(room: route.id), title: route.name))
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillChangeFrameNotification)) { n in
            guard let frame = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
            let up = ComposerShape.typing(keyboard: frame, screen: (n.object as? UIScreen ?? .main).bounds)
            if typing != up { typing = up }
        }
        .task { await read(all: true) }
        .onChange(of: client.swarmMoved[route.id] ?? 0) { _, _ in Task { await read() } }
        .onChange(of: client.conn) { _, c in if c == .online { Task { await read(all: true) } } }
        .confirmationDialog(Tr.k("ios.swarm.stop.ask"), isPresented: $stopping, titleVisibility: .visible) {
            Button(Tr.t("Stop"), role: .destructive) { act("stop") }.accessibilityIdentifier("data.swarm.stop.yes")
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
        .confirmationDialog(Tr.ios_swarm_remove_ask(name: removing?.name ?? ""), isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Remove"), role: .destructive) { if let m = removing { act("remove", ["thread": m.thread]) } }.accessibilityIdentifier("data.swarm.remove.yes")
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
        .sheet(isPresented: $adding) { DataSwarmAddSheet(client: client, room: route.id, places: board.room.places) { Task { await read() } } }
        .sheet(isPresented: $detailsOpen) {
            DataSwarmDetailSheet(
                title: board.room.name.isEmpty ? route.name : board.room.name,
                board: board,
                state: state,
                busy: busy,
                onOpenThread: { threadId in
                    detailsOpen = false
                    client.linkTarget = DLinkTarget(kind: .thread, id: threadId)
                },
                onAddMember: {
                    detailsOpen = false
                    adding = true
                },
                onRemoveMember: { m in
                    detailsOpen = false
                    removing = m
                },
                onAct: { a in
                    if a == "stop" {
                        detailsOpen = false
                        stopping = true
                    } else {
                        act(a)
                    }
                }
            )
        }
    }

    /// Toolbar menu keeping every swarm action (Overview, Project home while typing on Duo, Add member, Pause/Resume, Stop) 1–2 taps away even with the keyboard up.
    private var swarmMenu: some View {
        let edit = Swarm.canEditMembers(state, count: activeCount)
        return Menu {
            Button { detailsOpen = true } label: {
                Label(Tr.k("ios.swarm.goal"), systemImage: "info.circle")
            }
            if typing, barAtSide, let r = projectRoute, let open = onOpenProject {
                Button { open(r) } label: {
                    Label(streamed(r.title), systemImage: "folder")
                }
                .accessibilityLabel(streamed(Tr.t("Open project home") + ": " + r.title))
                .accessibilityIdentifier("data.swarm.project")
            }
            if edit.add {
                Button { adding = true } label: {
                    Label(Tr.k("ios.swarm.add"), systemImage: "person.badge.plus")
                }
            }
            if !Swarm.ended(state) {
                Divider()
                ForEach(Swarm.actions(state), id: \.self) { a in
                    Button(role: a == "stop" ? .destructive : nil) {
                        if a == "stop" { stopping = true } else { act(a) }
                    } label: {
                        Label(
                            streamed(Tr.t(a == "pause" ? "Pause" : a == "resume" ? "Resume" : "Stop")),
                            systemImage: a == "pause" ? "pause.fill" : a == "resume" ? "play.fill" : "stop.fill"
                        )
                    }
                    .disabled(busy)
                    .accessibilityIdentifier("data.swarm.act." + a)
                }
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.body.weight(.medium))
                .foregroundStyle(Kit.secondary)
                .frame(minWidth: Kit.touch, minHeight: Kit.touch)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(Tr.k("common.more"))
        .accessibilityIdentifier("data.swarm.more")
    }

    /// Single compact status & roster line (~40 pt, 44 pt tap target): state symbol + word, member/working count, compact color dots, and quick Pause/Resume.
    /// Full goal, tappable member list, add/remove, sync and Stop live in DataSwarmDetailSheet (1 tap).
    private var statusBar: some View {
        let stateText = board.room.reason.isEmpty ? Tr.t(state) : Tr.t(state) + " · " + Tr.t(board.room.reason)
        let countText = workingCount > 0
            ? Tr.gpui_swarm_row(n: activeCount, w: workingCount)
            : Tr.ios_swarm_members(n: activeCount)
        let primaryAction = Swarm.actions(state).first { $0 != "stop" }
        let activeMembers = board.members.filter { $0.state != "removed" }
        let unreachable = Swarm.unreachableMemberCount(board.members)

        return HStack(spacing: Kit.Space.small) {
            Button { detailsOpen = true } label: {
                HStack(spacing: Kit.Space.small) {
                    KitStatusLabel(status: dSwarmStatus(state), word: stateText)
                        .lineLimit(1).layoutPriority(1)
                        .accessibilityIdentifier("data.swarm.state")
                    if activeCount > 0 {
                        Text(verbatim: "·")
                            .font(Kit.TypeRole.meta)
                            .foregroundStyle(Kit.tertiary)
                        // whole words or a number, never a word cut short
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: Kit.Space.small) { memberDots(activeMembers); Text(streamed(countText)) }
                            Text(streamed(countText))
                            HStack(spacing: Kit.Space.tight) { memberDots(activeMembers); Text(verbatim: String(activeCount)) }
                        }
                        .font(Kit.TypeRole.meta)
                        .monospacedDigit()
                        .foregroundStyle(Kit.secondary)
                        .lineLimit(1)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel(streamed(countText))
                    }
                    if unreachable > 0 {
                        HStack(spacing: 3) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.caption2)
                            Text(verbatim: "\(unreachable)")
                                .font(Kit.TypeRole.meta.weight(.semibold))
                                .monospacedDigit()
                        }
                        .foregroundStyle(Kit.warn)
                        .accessibilityLabel(streamed(activeMembers.first(where: { !$0.reachSay.isEmpty })?.reachSay ?? Tr.t("Offline")))
                        .accessibilityIdentifier("data.swarm.unreachable")
                    }
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Kit.tertiary)
                        .accessibilityHidden(true)
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint(Tr.k("ios.swarm.goal"))

            // (at the largest text the row has no room: there it is in the menu and the sheet)
            if !typing, !dynamicTypeSize.isAccessibilitySize, Swarm.canEditMembers(state, count: activeCount).add {
                Button { adding = true } label: {
                    Image(systemName: "person.badge.plus")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(Kit.accent)
                        .frame(width: Kit.touch, height: Kit.touch)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Tr.k("ios.swarm.add"))
                .accessibilityIdentifier("data.swarm.add")
            }
            if !typing, let a = primaryAction {
                Button(streamed(Tr.t(a == "pause" ? "Pause" : "Resume"))) {
                    actionTick += 1
                    act(a)
                }
                .font(Kit.TypeRole.meta.weight(.semibold))
                .foregroundStyle(a == "resume" ? Kit.accent : Kit.ink)
                .padding(.horizontal, Kit.Space.medium)
                .frame(minHeight: 32)
                .background(a == "resume" ? Kit.accent.opacity(0.14) : Kit.well, in: Capsule())
                .frame(minHeight: Kit.touch)
                .contentShape(Rectangle())
                .buttonStyle(.plain)
                .disabled(busy)
                .accessibilityIdentifier("data.swarm.act." + a)
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .background(Kit.ground)
        .dChromeCap()
    }

    private func memberDots(_ members: [DSwarmMember]) -> some View {
        HStack(spacing: -3) {
            ForEach(members.prefix(5)) { m in
                Circle()
                    .fill(dSwarmColor(m.color))
                    .frame(width: 8, height: 8)
                    .overlay(Circle().stroke(Kit.ground, lineWidth: 1))
            }
        }
    }

    /// A swarm across machines: where it runs and how each machine answers, then what is wrong or was just put right, in the hub's words.
    private func syncStrip(_ sync: DSwarmSync) -> some View {
        let warn = sync.state != "live" || sync.tone == "warn"
        let status: KitStatus = sync.state == "live" ? .done : (sync.state == "reconnecting" ? .waiting : .failed)
        return HStack(alignment: .top, spacing: Kit.Space.small) {
            Image(systemName: status.symbol)
                .font(.caption.weight(.semibold))
                .foregroundStyle(status.color)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 2) {
                Text(streamed(sync.title))
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("data.swarm.sync.title")
                if !sync.say.isEmpty {
                    Text(streamed(sync.say))
                        .font(Kit.TypeRole.meta)
                        .foregroundStyle(sync.tone == "warn" ? Kit.warn : sync.tone == "ok" ? Kit.good : Kit.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("data.swarm.sync.say")
                }
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.small)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(warn ? Kit.warn.opacity(0.10) : Kit.ground)
        .accessibilityIdentifier("data.swarm.sync")
    }

    private var feed: some View {
        ChatFeed(items: board.posts, tag: "swarm") {
            LazyVStack(alignment: .leading, spacing: Kit.Space.medium) {
                if !firstRead.problem.isEmpty {
                    VStack(alignment: .leading, spacing: Kit.Space.small) {
                        Text(Tr.t(firstRead.problem)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad)
                        Button(Tr.t("Retry")) { Task { await read(all: true) } }.buttonStyle(.kitTinted)
                    }
                    .kitCard()
                } else if !firstRead.loaded {
                    DLoading(text: Tr.t(client.conn == .online ? "Loading the thread…" : "Connecting to the hub…"))
                }
                ForEach(board.posts) { p in
                    DataSwarmPost(
                        post: p,
                        claims: board.claims,
                        members: board.members,
                        authorOff: Swarm.off(p, board.members),
                        hubHasCopy: client.has("copy"),
                        allowRelativePaths: !board.room.project.isEmpty,
                        project: board.room.project
                    ).id(p.id)
                }
            }
            .padding(.horizontal, Kit.Space.gutter)
            .padding(.vertical, Kit.Space.medium)
        }.id(route.id)
    }

    private var composer: some View {
        RoomComposer(client: client, room: route.id, hint: Tr.k("ios.swarm.post"), tag: "swarm") { post in
            try await client.swarmPost(route.id, post)
            await read()
        }.id(route.id)
    }

    /// The board: whole at first and after a reconnect, else only what came after the newest post shown (`since`).
    private func read(all: Bool = false) async {
        do {
            let r = try await client.swarmGet(route.id, since: all ? "" : Swarm.since(board.posts))
            let posts = all ? r.posts : Swarm.merge(board.posts, r.posts)
            board = r; board.posts = posts; firstRead.received()
            client.roomPosting(route.id).seen(r.posts.map(\.id))
        } catch { firstRead.failed(error.localizedDescription) }
    }
    private func act(_ a: String, _ extra: [String: Any] = [:]) {
        busy = true; error = ""
        Task {
            do { try await client.swarmAct(route.id, a, extra) } catch { self.error = error.localizedDescription }
            busy = false; await read()
        }
    }
}

/// Native overview & roster sheet opened from the compact Swarm Status Bar.
private struct DataSwarmDetailSheet: View {
    let title: String
    let board: DSwarmBoard
    let state: String
    let busy: Bool
    let onOpenThread: (String) -> Void
    let onAddMember: () -> Void
    let onRemoveMember: (DSwarmMember) -> Void
    let onAct: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let active = Swarm.activeMemberCount(board.members)
        let edit = Swarm.canEditMembers(state, count: active)
        let stateText = board.room.reason.isEmpty ? Tr.t(state) : Tr.t(state) + " · " + Tr.t(board.room.reason)

        NavigationStack {
            List {
                Section {
                    HStack {
                        KitStatusLabel(status: dSwarmStatus(state), word: stateText)
                        Spacer()
                        Text(Tr.ios_swarm_members(n: active))
                            .font(Kit.TypeRole.meta)
                            .monospacedDigit()
                            .foregroundStyle(Kit.secondary)
                    }
                    .kitListRow()
                    if !board.room.goal.isEmpty {
                        Text(board.room.goal)
                            .font(Kit.TypeRole.row)
                            .foregroundStyle(Kit.ink)
                            .padding(.vertical, Kit.Space.tight)
                            .accessibilityIdentifier("data.swarm.goal")
                            .kitListRow()
                    }
                } header: {
                    KitSectionHeader(title: Tr.k("ios.swarm.goal"))
                }

                if let sync = board.room.sync {
                    Section {
                        VStack(alignment: .leading, spacing: Kit.Space.tight) {
                            Text(streamed(sync.title)).font(Kit.TypeRole.detail).foregroundStyle(Kit.ink)
                            if !sync.say.isEmpty {
                                Text(streamed(sync.say))
                                    .font(Kit.TypeRole.meta)
                                    .foregroundStyle(sync.tone == "warn" ? Kit.warn : sync.tone == "ok" ? Kit.good : Kit.secondary)
                            }
                        }
                        .padding(.vertical, Kit.Space.tight)
                        .kitListRow()
                    }
                }

                Section {
                    ForEach(board.members) { m in
                        let st = dMemberStatus(m.state)
                        let display = Swarm.memberDisplayName(m)
                        Button {
                            if !m.thread.isEmpty { onOpenThread(m.thread) }
                        } label: {
                            KitRow(title: display == "Member" ? Tr.k("bots.member") : display, strong: m.state == "working") {
                                Circle()
                                    .fill(dSwarmColor(m.color))
                                    .frame(width: 10, height: 10)
                            } detail: {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: Kit.Space.small) {
                                        KitStatusLabel(status: st, word: Tr.t(m.state))
                                        if !m.role.isEmpty, m.role != display {
                                            Text(streamed(m.role)).foregroundStyle(Kit.secondary)
                                        }
                                        DSwarmMachineBadge(machine: m.machine, off: !m.reachSay.isEmpty)
                                    }
                                    if !m.reachSay.isEmpty {
                                        Text(streamed(m.reachSay))
                                            .font(Kit.TypeRole.meta)
                                            .foregroundStyle(Kit.warn)
                                            .fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                            }
                        }
                        .buttonStyle(KitRowPress())
                        .disabled(m.thread.isEmpty)
                        .accessibilityLabel(streamed([m.about.isEmpty ? display : m.about, Tr.t(m.state), m.reachSay].filter { !$0.isEmpty }.joined(separator: ", ")))
                        .accessibilityIdentifier("data.swarm.member." + m.name)
                        .kitListRow()
                        .contextMenu {
                            if !m.about.isEmpty { Text(streamed(m.about)) }
                            if edit.remove && !m.thread.isEmpty && m.state != "removed" {
                                Button(Tr.t("Remove"), systemImage: "minus.circle", role: .destructive) { onRemoveMember(m) }
                            }
                        }
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            if edit.remove && !m.thread.isEmpty && m.state != "removed" {
                                Button(Tr.t("Remove"), role: .destructive) { onRemoveMember(m) }
                            }
                        }
                    }
                    if edit.add {
                        Button { onAddMember() } label: {
                            Label(Tr.k("ios.swarm.add"), systemImage: "person.badge.plus")
                                .font(Kit.TypeRole.row)
                                .foregroundStyle(Kit.accent)
                                .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                        }
                        .buttonStyle(KitRowPress())
                        .accessibilityIdentifier("data.swarm.add")
                        .kitListRow()
                    }
                } header: {
                    KitSectionHeader(title: Tr.t("Members"), count: active)
                }

                if !Swarm.ended(state) {
                    Section {
                        ForEach(Swarm.actions(state), id: \.self) { a in
                            let isStop = a == "stop"
                            Button(role: isStop ? .destructive : nil) {
                                onAct(a)
                            } label: {
                                Label(
                                    streamed(Tr.t(a == "pause" ? "Pause" : a == "resume" ? "Resume" : "Stop")),
                                    systemImage: a == "pause" ? "pause.fill" : a == "resume" ? "play.fill" : "stop.fill"
                                )
                                .font(Kit.TypeRole.row.weight(.medium))
                                .foregroundStyle(isStop ? Kit.bad : Kit.ink)
                                .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                            }
                            .buttonStyle(KitRowPress())
                            .disabled(busy)
                            .kitListRow()
                        }
                    }
                }
            }
            .kitList()
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(Tr.t("Done")) { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .dataSheet()
    }
}

private struct SwarmMetadata<Content: View>: View {
    var alignment: HorizontalAlignment = .leading
    @ViewBuilder var content: () -> Content

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6, content: content)
            VStack(alignment: alignment, spacing: 4, content: content)
        }
    }
}

/// One post of the board: the member's colour, soft tinted tag pills, clean claim file chips; the hub's own posts quiet, a held one dimmed,
/// a synthesis in an elevated card of its own.
struct DataSwarmPost: View {
    let post: DSwarmPost
    let claims: [DSwarmClaim]
    var members: [DSwarmMember] = []
    var authorOff = false    // its author's machine does not answer now
    var hubHasCopy = false   // feature copy: the post's `copy` is the hub's whole list
    var allowRelativePaths = false
    var project = ""
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var selecting = false   // Select text, pressed on this post
    // long-press: Copy and Select text; none while its words are being selected
    @ViewBuilder private var menu: some View {
        if !selecting, !post.text.isEmpty {
            Button(Tr.t("Copy"), systemImage: "doc.on.doc") { UIPasteboard.general.string = post.text }
            DSelectButton(on: $selecting)
        }
    }
    var body: some View {
        let look = Swarm.look(post)
        let mine = Swarm.isUserBubble(post)
        Group {
            if mine {
                let bubbleShape = RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous)
                HStack {
                    Spacer(minLength: 36)
                    VStack(alignment: .trailing, spacing: 4) {
                        VStack(alignment: .leading, spacing: 6) {
                            DataMarkdown(text: post.text, thread: post.thread, entry: post.id, images: post.images, copy: Copyable.list(post.copy, hubHasCopy: hubHasCopy), allowRelativePaths: allowRelativePaths, fillWidth: false, project: project, links: post.links, selecting: $selecting)
                            if !post.files.isEmpty { files }
                        }
                        .padding(.horizontal, 13)
                        .padding(.vertical, 9)
                        .background(Kit.card, in: bubbleShape)
                        .clipShape(bubbleShape)
                        .overlay { if contrast == .increased { bubbleShape.strokeBorder(Kit.secondary, lineWidth: 1) } }
                        .contentShape(.contextMenuPreview, bubbleShape)
                        .contextMenu { menu }
                        SwarmMetadata(alignment: .trailing) {
                            ForEach(Swarm.labels(post), id: \.self) { t in tagPill(t) }
                            if !post.held.isEmpty { Text(Tr.ios_swarm_held(why: Tr.t(post.held))).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary) }
                            if post.pending && !post.pendingSay.isEmpty { Text(post.pendingSay).font(Kit.TypeRole.meta).foregroundStyle(Kit.warn).accessibilityIdentifier("data.swarm.post.pending." + post.id) }
                            Text(dAgo(Swarm.ms(post.at))).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.tertiary)
                        }.dChromeCap()
                    }
                }
                .padding(.vertical, 2)
                .opacity(look == .held ? 0.5 : 1)
            } else {
                switch look {
                case .hub:
                    HStack(alignment: .top, spacing: 6) {
                        Image(systemName: "info.circle")
                            .font(.caption)
                            .foregroundStyle(Kit.tertiary)
                            .padding(.top, 2)
                        Text(post.text)
                            .font(Kit.TypeRole.meta)
                            .foregroundStyle(Kit.secondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.horizontal, Kit.Space.medium)
                    .padding(.vertical, Kit.Space.small)
                    .background(Kit.card, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                case .synthesis:
                    HStack(alignment: .top, spacing: Kit.Space.medium) {
                        RoundedRectangle(cornerRadius: 2)
                            .fill(Kit.accent)
                            .frame(width: 3)
                        VStack(alignment: .leading, spacing: Kit.Space.small) {
                            SwarmMetadata {
                                Label(Tr.t("synthesis"), systemImage: "sparkles")
                                    .font(Kit.TypeRole.meta.weight(.semibold))
                                    .foregroundStyle(Kit.accent)
                                Text(who)
                                    .font(Kit.TypeRole.meta.weight(.semibold))
                                    .foregroundStyle(Kit.ink)
                                DSwarmMachineBadge(machine: post.machine, off: authorOff)
                            }
                            DataMarkdown(text: post.text, thread: post.thread, entry: post.id, images: post.images, copy: Copyable.list(post.copy, hubHasCopy: hubHasCopy), allowRelativePaths: allowRelativePaths, project: project, links: post.links, selecting: $selecting)
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    .kitCard(padding: Kit.Space.gutter, corner: Kit.Corner.card)
                    .contentShape(Rectangle())
                    .contextMenu { menu }
                    .padding(.vertical, Kit.Space.tight)
                default:
                    HStack(alignment: .top, spacing: 10) {
                        RoundedRectangle(cornerRadius: 1.5)
                            .fill(authorColor)
                            .frame(width: 3)
                            .padding(.top, 3)
                        VStack(alignment: .leading, spacing: 4) {
                            SwarmMetadata {
                                Text(who)
                                    .font(Kit.TypeRole.detail.weight(.semibold))
                                    .foregroundStyle(Kit.ink)
                                DSwarmMachineBadge(machine: post.machine, off: authorOff)
                                ForEach(Swarm.labels(post), id: \.self) { t in tagPill(t) }
                                Text(dAgo(Swarm.ms(post.at)))
                                    .font(Kit.TypeRole.meta)
                                    .monospacedDigit()
                                    .foregroundStyle(Kit.tertiary)
                            }
                            DataMarkdown(text: post.text, thread: post.thread, entry: post.id, images: post.images, copy: Copyable.list(post.copy, hubHasCopy: hubHasCopy), allowRelativePaths: allowRelativePaths, project: project, links: post.links, selecting: $selecting)
                            if !post.files.isEmpty { files }
                            if !post.held.isEmpty {
                                Text(Tr.ios_swarm_held(why: Tr.t(post.held)))
                                    .font(Kit.TypeRole.meta)
                                    .foregroundStyle(Kit.tertiary)
                            }
                            if post.pending && !post.pendingSay.isEmpty {
                                Text(post.pendingSay)
                                    .font(Kit.TypeRole.meta)
                                    .foregroundStyle(Kit.warn)
                                    .accessibilityIdentifier("data.swarm.post.pending." + post.id)
                            }
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    .contentShape(Rectangle())
                    .contextMenu { menu }
                    .opacity(look == .held ? 0.5 : 1)
                }
            }
        }.accessibilityIdentifier("data.swarm.post." + post.id)
    }
    private var who: String {
        let name = Swarm.authorDisplayName(post, members: members)
        if name.isEmpty { return Tr.t("you") }
        return name == "Member" ? Tr.k("bots.member") : name
    }
    /// The author's colour is on the bar alone (as words some of them are too pale to read); a post without one takes its member's.
    private var authorColor: Color {
        dSwarmColor(Swarm.authorColor(post, members: members))
    }
    private func tagPill(_ t: String) -> some View {
        let colors = dTagColors(t)
        return Text(Tr.t(t))
            .font(Kit.TypeRole.meta.weight(.medium))
            .foregroundStyle(colors.fg)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(colors.bg, in: Capsule())
    }
    private var files: some View {
        let waiting = Swarm.waiting(post, claims), open = Swarm.open(post, claims)
        // a swarm across machines words the claim itself (whose it is, whom it waits for, a holder out of reach); one machine's shows only a wait
        let line = Swarm.claimLine(post, claims)
        return VStack(alignment: .leading, spacing: 4) {
            ForEach(post.files, id: \.self) { f in
                HStack(spacing: 6) {
                    Image(systemName: waiting ? "lock.fill" : "doc.text")
                        .font(.caption2)
                        .foregroundStyle(waiting ? Kit.warn : (open ? Kit.secondary : Kit.tertiary))
                    Text(f)
                        .dmono(11)
                        .foregroundStyle(open ? Kit.ink : Kit.tertiary)
                        .lineLimit(1)
                        .truncationMode(.head)
                    if waiting && line == nil {
                        Text(Tr.t("waiting"))
                            .font(Kit.TypeRole.meta.weight(.semibold))
                            .foregroundStyle(Kit.warn)
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(waiting ? Kit.warn.opacity(0.14) : Kit.card, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
            }
            if let line {
                Text(streamed(line.line))
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(line.off || waiting ? Kit.warn : Kit.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("data.swarm.claim.line." + post.id)
            }
        }
    }
}

/// A member row: provider, model (from `models.list`) and an optional role.
private struct DataSwarmMemberRow: View {
    @Binding var member: DSwarmMemberDraft
    let models: [String: [DModelRow]]
    /// where it may run (the hub's places; empty with no machine linked: no choice is shown)
    var places: [DSwarmPlace] = []
    let index: Int
    let remove: (() -> Void)?
    @State private var showModelSheet = false
    var body: some View {
        let choices = models[member.provider] ?? []
        let modelLabel = member.model.isEmpty ? Tr.t("default") : (choices.first { $0.value == member.model }?.label ?? member.model)
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(spacing: Kit.Space.small) {
                Menu {
                    ForEach(Swarm.providers(models), id: \.self) { p in Button(streamed(p)) { member.provider = p; member.model = "" } }
                } label: { pick(member.provider.isEmpty ? Tr.t("Provider") : member.provider, provider: member.provider) }
                    .accessibilityIdentifier("data.swarm.member.provider.\(index)")
                if choices.count > 8 {
                    Button { showModelSheet = true } label: { pick(modelLabel) }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("data.swarm.member.model.\(index)")
                        .sheet(isPresented: $showModelSheet) {
                            DataSwarmModelSheet(choices: choices, selected: $member.model)
                        }
                } else {
                    Menu {
                        Button(Tr.t("default")) { member.model = "" }
                        ForEach(choices, id: \.value) { m in Button(streamed(m.label)) { member.model = m.value }.disabled(!m.ok) }
                    } label: { pick(modelLabel) }
                        .accessibilityIdentifier("data.swarm.member.model.\(index)")
                }
                if let remove {
                    Button(action: remove) {
                        Image(systemName: "minus.circle.fill")
                            .font(.body)
                            .foregroundStyle(Kit.secondary)
                            .frame(width: Kit.touch, height: Kit.touch)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Tr.t("Remove"))
                    .accessibilityIdentifier("data.swarm.member.remove.\(index)")
                }
            }
            if !places.isEmpty {
                Menu {
                    ForEach(places) { p in Button(Swarm.placeLabel(p)) { member.machine = p.value }.disabled(!p.ok) }
                } label: { pick(Swarm.placeLabel(member.machine, places)) }
                    .accessibilityIdentifier("data.swarm.member.machine.\(index)")
            }
            TextField(Tr.k("ios.swarm.role"), text: $member.role)
                .font(Kit.TypeRole.detail)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .padding(.horizontal, Kit.Space.medium)
                .frame(minHeight: Kit.touch)
                .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                .accessibilityIdentifier("data.swarm.member.role.\(index)")
        }
        .padding(.vertical, Kit.Space.tight)
    }
    private func pick(_ s: String, provider: String = "") -> some View {
        HStack(spacing: 6) {
            if !provider.isEmpty { ProviderMark(provider: provider, size: 14) }
            Text(s)
                .font(Kit.TypeRole.detail)
                .foregroundStyle(Kit.ink)
                .lineLimit(2)
                .truncationMode(.middle)
            Spacer(minLength: 0)
            Image(systemName: "chevron.up.chevron.down")
                .font(.caption2)
                .foregroundStyle(Kit.tertiary)
        }
        .padding(.horizontal, 10)
        .frame(maxWidth: .infinity, minHeight: Kit.touch)
        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
    }
}

/// Searchable model picker sheet for swarm members when a provider exposes a large model catalog.
private struct DataSwarmModelSheet: View {
    let choices: [DModelRow]
    @Binding var selected: String
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""
    var body: some View {
        let filtered = Swarm.filterModels(choices, query: query)
        let showDefault = Swarm.matchesModelQuery(query, fields: ["default", Tr.t("Default")])
        NavigationStack {
            VStack(spacing: 0) {
                HStack(spacing: Kit.Space.small) {
                    Image(systemName: "magnifyingglass").font(.subheadline).foregroundStyle(Kit.tertiary)
                    TextField(Tr.k("gpui.search.models"), text: $query)
                        .font(Kit.TypeRole.row)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .accessibilityIdentifier("data.swarm.model.search")
                    if !query.isEmpty {
                        Button { query = "" } label: {
                            Image(systemName: "xmark.circle.fill").font(.subheadline).foregroundStyle(Kit.tertiary)
                                .frame(width: Kit.touch, height: Kit.touch)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(Tr.k("common.clear"))
                    }
                }
                .padding(.horizontal, Kit.Space.medium)
                .frame(minHeight: Kit.touch)
                .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                .padding(.horizontal, Kit.Space.gutter)
                .padding(.vertical, Kit.Space.small)

                List {
                    if showDefault {
                        Button { selected = ""; dismiss() } label: {
                            HStack {
                                Text(Tr.t("Default")).font(Kit.TypeRole.row).foregroundStyle(Kit.ink)
                                Spacer()
                                if selected.isEmpty { Image(systemName: "checkmark").font(.subheadline.weight(.semibold)).foregroundStyle(Kit.accent) }
                            }.frame(minHeight: Kit.touch).contentShape(Rectangle())
                        }
                        .buttonStyle(KitRowPress())
                        .kitListRow()
                        .accessibilityIdentifier("data.swarm.pick.model.default")
                    }
                    ForEach(filtered, id: \.value) { m in
                        Button { selected = m.value; dismiss() } label: {
                            HStack(spacing: Kit.Space.small) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(streamed(m.label)).font(Kit.TypeRole.row).foregroundStyle(m.ok ? Kit.ink : Kit.tertiary)
                                    if m.label != m.value { Text(verbatim: streamed(m.value)).dmono(12).foregroundStyle(Kit.tertiary) }
                                    if !m.ok, !m.why.isEmpty { Text(Tr.t(m.why)).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary) }
                                }
                                Spacer(minLength: Kit.Space.small)
                                if selected == m.value { Image(systemName: "checkmark").font(.subheadline.weight(.semibold)).foregroundStyle(Kit.accent) }
                            }.frame(minHeight: Kit.touch).contentShape(Rectangle())
                        }
                        .buttonStyle(KitRowPress())
                        .disabled(!m.ok)
                        .kitListRow()
                        .accessibilityIdentifier("data.swarm.pick.model.\(m.value)")
                    }
                    if !showDefault && filtered.isEmpty {
                        Text(Tr.t("Nothing matches"))
                            .font(Kit.TypeRole.detail)
                            .foregroundStyle(Kit.tertiary)
                            .kitListRow()
                    }
                }
                .kitList()
            }
            .background(Kit.ground)
            .navigationTitle(Tr.t("Model"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(Tr.t("Done")) { dismiss() }
                        .accessibilityIdentifier("data.swarm.model.done")
                }
            }
        }
        .presentationDetents([.large]).presentationDragIndicator(.visible).dataSheet()
    }
}

/// New swarm: topic, goal, seed and 2 to 128 members; Start sends `swarm.create` and opens the swarm.
struct DataNewSwarmSheet: View {
    let client: DataClient
    let project: String
    let started: (DSwarmRoute) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var topic = ""
    @State private var goal = ""
    @State private var seed = ""
    @State private var members: [DSwarmMemberDraft] = []
    @State private var models: [String: [DModelRow]] = [:]
    @State private var modelProblem = ""
    @State private var modelAttempt = 0
    @State private var busy = false
    @State private var error = ""
    private var owner: DProject? { client.projects.first { $0.id == project } }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    if let o = owner {
                        Text(o.title)
                            .font(Kit.TypeRole.meta)
                            .foregroundStyle(Kit.secondary)
                            .kitListRow()
                    }
                    TextField(Tr.k("ios.swarm.topic"), text: $topic)
                        .font(Kit.TypeRole.row)
                        .frame(minHeight: Kit.touch)
                        .kitListRow()
                        .accessibilityIdentifier("data.swarm.new.topic")
                    TextField(Tr.k("ios.swarm.goal"), text: $goal, axis: .vertical)
                        .font(Kit.TypeRole.row)
                        .lineLimit(1...3)
                        .padding(.vertical, Kit.Space.small)
                        .frame(minHeight: Kit.touch)
                        .kitListRow()
                        .accessibilityIdentifier("data.swarm.new.goal")
                    TextField(Tr.k("ios.swarm.seed"), text: $seed, axis: .vertical)
                        .font(Kit.TypeRole.row)
                        .lineLimit(3...8)
                        .padding(.vertical, Kit.Space.small)
                        .kitListRow()
                        .accessibilityIdentifier("data.swarm.new.seed")
                }

                Section {
                    if !modelProblem.isEmpty {
                        VStack(alignment: .leading, spacing: Kit.Space.small) {
                            Text(Tr.t(modelProblem)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad)
                            Button(Tr.t("Retry")) { modelAttempt += 1 }.buttonStyle(.kitTinted)
                        }
                        .padding(.vertical, Kit.Space.tight)
                        .kitListRow()
                    }
                    ForEach($members) { $m in
                        let i = members.firstIndex { $0.id == m.id } ?? 0, id = m.id
                        DataSwarmMemberRow(member: $m, models: models, places: client.swarmPlaces, index: i, remove: members.count > Swarm.minMembers ? { members.removeAll { $0.id == id } } : nil)
                            .kitListRow()
                    }
                    if members.count < Swarm.maxMembers {
                        Button { members.append(Swarm.draft(models)) } label: {
                            Label(Tr.k("ios.swarm.add"), systemImage: "plus.circle")
                                .font(Kit.TypeRole.row)
                                .foregroundStyle(Kit.accent)
                                .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                        }
                        .buttonStyle(KitRowPress())
                        .kitListRow()
                        .accessibilityIdentifier("data.swarm.new.add")
                    }
                } header: {
                    KitSectionHeader(title: Tr.t("Members"), count: members.count)
                }

                if !error.isEmpty {
                    Section {
                        Text(Tr.t(error)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad).kitListRow()
                    }
                }
            }
            .kitList()
            .navigationTitle(Tr.k("ios.swarm.new"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(Tr.t("Cancel")) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(streamed(Tr.t(busy ? "Starting…" : "Start"))) { Task { await start() } }
                        .fontWeight(.semibold)
                        .disabled(busy || !Swarm.canCreate(topic: topic, members: members))
                        .accessibilityIdentifier("data.swarm.new.start")
                }
            }
        }
        .presentationDetents([.large]).presentationDragIndicator(.visible).dataSheet()
        .task(id: modelAttempt) {
            modelProblem = ""
            do {
                let choices = try await client.modelsList()
                guard !Task.isCancelled else { return }
                guard !Swarm.providers(choices).isEmpty else { modelProblem = Tr.k("gpui.no.models"); return }
                models = choices
                members = Swarm.drafts(models, keeping: members)
            } catch { if !Task.isCancelled { modelProblem = error.localizedDescription } }
        }
        .task { await client.loadSwarms() }
    }
    private func start() async {
        busy = true; defer { busy = false }; error = ""
        do {
            let room = try await client.swarmCreate(Swarm.createParams(project: project, topic: topic, goal: goal, seed: seed, members: members))
            dismiss(); started(DSwarmRoute(id: room, name: topic.trimmingCharacters(in: .whitespacesAndNewlines)))
        } catch { self.error = error.localizedDescription }
    }
}

/// Add member: one member row; Add sends `swarm.act add`.
struct DataSwarmAddSheet: View {
    let client: DataClient
    let room: String
    /// where the member may run (the board's `room.places`)
    var places: [DSwarmPlace] = []
    let added: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var member = DSwarmMemberDraft()
    @State private var models: [String: [DModelRow]] = [:]
    @State private var modelProblem = ""
    @State private var modelAttempt = 0
    @State private var busy = false
    @State private var error = ""
    var body: some View {
        NavigationStack {
            List {
                Section {
                    DataSwarmMemberRow(member: $member, models: models, places: places, index: 0, remove: nil)
                        .kitListRow()
                }
                if !modelProblem.isEmpty {
                    Section {
                        VStack(alignment: .leading, spacing: Kit.Space.small) {
                            Text(Tr.t(modelProblem)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad)
                            Button(Tr.t("Retry")) { modelAttempt += 1 }.buttonStyle(.kitTinted)
                        }
                        .padding(.vertical, Kit.Space.tight)
                        .kitListRow()
                    }
                }
                if !error.isEmpty {
                    Section {
                        Text(Tr.t(error)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad).kitListRow()
                    }
                }
            }
            .kitList()
            .navigationTitle(Tr.k("ios.swarm.add"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(Tr.t("Cancel")) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(Tr.t("Add")) { Task { await add() } }
                        .fontWeight(.semibold)
                        .disabled(busy || member.provider.isEmpty)
                        .accessibilityIdentifier("data.swarm.add.go")
                }
            }
        }
        .presentationDetents([.medium, .large]).presentationDragIndicator(.visible).dataSheet()
        .task(id: modelAttempt) {
            modelProblem = ""
            do {
                let choices = try await client.modelsList()
                guard !Task.isCancelled else { return }
                guard !Swarm.providers(choices).isEmpty else { modelProblem = Tr.k("gpui.no.models"); return }
                models = choices
                member = Swarm.draft(models, keeping: member)
            } catch { if !Task.isCancelled { modelProblem = error.localizedDescription } }
        }
    }
    private func add() async {
        busy = true; defer { busy = false }; error = ""
        var p: [String: Any] = [:]; for (k, v) in Swarm.member(member) { p[k] = v }
        do { try await client.swarmAct(room, "add", p); dismiss(); added() } catch { self.error = error.localizedDescription }
    }
}

/// Both kinds of room write in the field a thread has (ConversationDock), with a thread's picture preparation and previews.
struct RoomComposer: View {
    let client: DataClient
    let room: String
    let hint: String
    let tag: String
    let send: (RoomPosting.Post) async throws -> Void
    /// the draft and the post on its way, apart; the words are on disk as they are typed, as a thread's draft
    private var posting: RoomPosting { client.roomPosting(room) }
    @State private var picked: [PhotosPickerItem] = []
    @State private var library = false
    @State private var camera = false
    @State private var drawing = false
    @State private var choosing = false
    @State private var busy = false // pictures are being read; never a post on its way
    @State private var notice = ""
    @State private var keyboardUp = false
    @State private var sendTick = 0
    @FocusState private var writing: Bool

    var body: some View {
        @Bindable var posting = posting
        let canSend = posting.post == nil && Swarm.canPost(posting.draft, images: posting.images.count)
        let above = posting.post != nil || !notice.isEmpty || !posting.images.isEmpty
        ConversationDock(
            above: above ? AnyView(VStack(spacing: Kit.Space.small) {
                if let post = posting.post { outgoing(post) }
                if !notice.isEmpty {
                    Text(notice)
                        .font(Kit.TypeRole.meta)
                        .foregroundStyle(Kit.bad)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                DataPendingPics(pending: $posting.images)
            }) : nil,
            plus: AnyView(plus),
            field: AnyView(TextField(hint, text: $posting.draft, axis: .vertical)
                .font(.body)
                .lineLimit(Swarm.composerLineLimit(keyboardUp: keyboardUp))
                .focused($writing)
                .accessibilityIdentifier("data.\(tag).composer")
                // 44 pt with one line, and a press beside the words is a press of the field
                .padding(.vertical, 11).frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle()).onTapGesture { writing = true }),
            fills: true,
            buttons: AnyView(Button {
                if let post = posting.begin() {
                    sendTick += 1
                    go(post)
                }
            } label: {
                ConversationRoundLabel(symbol: "arrow.up", look: .filled).dTapSquare(ComposerShape.item)
            }
            .buttonStyle(.plain)
            .disabled(!canSend)
            .accessibilityLabel(Tr.t("Post"))
            .accessibilityIdentifier(tag == "room" ? "data.room.post" : "data.swarm.send")
            .fixedSize().dChromeCap())
        )
        .padding(.horizontal, 8).padding(.bottom, keyboardUp ? 4 : 6).padding(.top, 2)
        .chatSurface(Kit.ground)
        .kitHaptic(.sent, trigger: sendTick)
        .disabled(busy)
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillChangeFrameNotification)) { n in
            guard let frame = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
            let up = ComposerShape.typing(keyboard: frame, screen: (n.object as? UIScreen ?? .main).bounds)
            if keyboardUp != up { keyboardUp = up }
        }
        .fullScreenCover(isPresented: $drawing) { DataPadView { add([$0]) } }
        .fullScreenCover(isPresented: $camera) { DCamera { data in camera = false; if let data { add([data]) } }.ignoresSafeArea() }
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.image]) { result in
            guard let url = try? result.get() else { return }
            busy = true
            Task {
                let data = await Task.detached {
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    return try? Data(contentsOf: url, options: .mappedIfSafe)
                }.value
                add(data.map { [$0] } ?? [])
            }
        }
        .photosPicker(isPresented: $library, selection: $picked, maxSelectionCount: max(1, 4 - posting.images.count), matching: .images)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            busy = true
            Task {
                var raw: [Data] = []
                for item in items {
                    if let data = try? await item.loadTransferable(type: Data.self) { raw.append(data) }
                }
                picked = []
                add(raw)
            }
        }
    }

    private var plus: some View {
        Menu {
            Button(Tr.k("native.attach.paste"), systemImage: "doc.on.clipboard") {
                if let data = UIPasteboard.general.image?.pngData() { add([data]) }
                else { notice = Tr.k("android.picture.bad") }
            }
            Button(Tr.t("Choose a photo"), systemImage: "photo") { library = true }
            if UIImagePickerController.isSourceTypeAvailable(.camera) {
                Button(Tr.t("Take a photo"), systemImage: "camera") { camera = true }
            }
            Button(Tr.t("Choose a file"), systemImage: "doc") { choosing = true }
            Button(Tr.t("Draw"), systemImage: "pencil.tip") { drawing = true }
        } label: {
            Image(systemName: "plus").font(.system(size: 18, weight: .medium)).foregroundStyle(Kit.secondary)
                .frame(width: ComposerShape.item, height: ComposerShape.item)
                .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
        }
        .menuOrder(.fixed)
        .padding(-max(0, 44 - ComposerShape.item) / 2) // (outside, as a thread's: a Menu takes presses in its own bounds only)
        .disabled(posting.images.count >= 4)
        .accessibilityLabel(Tr.t("Attach pictures"))
        .accessibilityIdentifier("data.\(tag).attach")
    }

    private func add(_ raw: [Data]) {
        busy = true
        Task {
            let images = await Task.detached { raw.compactMap { DataClient.prepared($0) } }.value
            posting.images = Array((posting.images + images).prefix(4))
            notice = images.isEmpty || images.count != raw.count ? Tr.k("android.picture.bad") : ""
            busy = false
        }
    }

    /// The post on its way, or not sent with its reason, Retry and Remove.
    private func outgoing(_ post: RoomPosting.Post) -> some View {
        HStack(alignment: .center, spacing: Kit.Space.small) {
            VStack(alignment: .leading, spacing: 2) {
                if !post.text.isEmpty { Text(verbatim: streamed(post.text)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(2) }
                if !post.images.isEmpty { Label(String(post.images.count), systemImage: "photo").font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
                if posting.sending {
                    Text(Tr.k("native.thread.sending")).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary).accessibilityIdentifier("data.\(tag).sending")
                } else {
                    Text(posting.error.isEmpty ? Tr.k("surface.not.sent") : streamed(Tr.t(posting.error))).font(Kit.TypeRole.meta).foregroundStyle(Kit.bad).accessibilityIdentifier("data.\(tag).unsent")
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
            if !posting.sending {
                Button(Tr.t("Retry")) { if let post = posting.retry() { go(post) } }.buttonStyle(.kitTinted).accessibilityIdentifier("data.\(tag).retry")
                Button(Tr.t("Remove")) { posting.remove() }.buttonStyle(KitButton(kind: .plain, destructive: true)).accessibilityIdentifier("data.\(tag).remove")
            }
        }
        .padding(.horizontal, Kit.Space.medium)
        .padding(.vertical, Kit.Space.small)
        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
    }

    private func go(_ post: RoomPosting.Post) {
        notice = ""
        let posting = posting
        Task {
            do { try await send(post); posting.answered(post.id, error: nil) }
            catch { posting.answered(post.id, error: error.localizedDescription) }
        }
    }
}
