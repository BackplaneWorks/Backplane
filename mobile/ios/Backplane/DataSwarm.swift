import SwiftUI
import PhotosUI
import UniformTypeIdentifiers

// Swarms on the phone (docs/SWARM.md, Client data and UI; feature `swarm`): a project's row for each live swarm, the swarm's screen (members, state,
// the board as one feed, a composer) and the New swarm sheet. What to show is the hub's; the few choices made here are SwarmModel.swift's pure functions.

/// A member's or a post's colour, as the hub gives it ("#rrggbb").
private func dSwarmColor(_ css: String) -> Color { Color(css: css) ?? BackplaneDesign.faint }
/// A member's state as a dot: the thread's own colours, a waiting member like an asking thread.
private func dMemberDot(_ state: String) -> Color {
    switch state { case "working": BackplaneDesign.ok; case "waiting", "failed": BackplaneDesign.bad; case "reconnecting", "offline", "connecting": BackplaneDesign.warn; default: BackplaneDesign.faint }
}
/// The badge of a member that runs on another machine (`@Desk`), after its name on its chip, its posts and its claims; nothing for a member here.
/// `off`: its machine does not answer.
private struct DSwarmMachineBadge: View {
    let machine: String
    var off = false
    var body: some View {
        if let b = Swarm.badge(machine) {
            Text(streamed(b)).dmono(10).foregroundStyle(off ? BackplaneDesign.warn : BackplaneDesign.dim).padding(.horizontal, 4).frame(minHeight: 16)
                .dbox(off ? BackplaneDesign.warn : BackplaneDesign.line, fill: BackplaneDesign.raised).accessibilityIdentifier("data.swarm.machine." + machine)
        }
    }
}

/// One swarm on its project's list: its name, state and member count.
struct DataSwarmRow: View {
    let row: DSwarmRow
    let open: () -> Void
    var body: some View {
        Button(action: open) {
            HStack(spacing: 8) {
                Image(systemName: "circle.hexagongrid").font(.system(size: 12)).foregroundStyle(row.state == "paused" ? BackplaneDesign.warn : BackplaneDesign.accent).frame(width: 16)
                VStack(alignment: .leading, spacing: 1) {
                    Text(row.name).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(2)
                    // one across machines says where, in the hub's line ("2 on Desk", "home: Bench · offline")
                    if !row.spans.isEmpty { Text(streamed(row.spans)).dmono(10).foregroundStyle(BackplaneDesign.faint).lineLimit(1).truncationMode(.middle).accessibilityIdentifier("data.swarm.row.spans." + row.id) }
                }
                Spacer(minLength: 4)
                VStack(alignment: .trailing, spacing: 3) {
                    Text(Tr.t(row.state)).dmono(11).foregroundStyle(row.state == "paused" ? BackplaneDesign.warn : BackplaneDesign.faint)
                    Text(Tr.ios_swarm_members(n: row.members)).dmono(11).foregroundStyle(BackplaneDesign.faint)
                }
            }.padding(.leading, 30).padding(.trailing, 12).padding(.vertical, 6).frame(minHeight: 48).contentShape(Rectangle())
        }.buttonStyle(.plain).dataRow().accessibilityIdentifier("data.swarm.row." + row.id)
    }
}

/// The swarm's screen: member chips, the goal and state with its controls, the board, a composer.
struct DataSwarmView: View {
    let client: DataClient
    let route: DSwarmRoute
    var onOpenProject: ((DProjectRoute) -> Void)? = nil
    @State private var board = DSwarmBoard()
    @State private var firstRead = SwarmFirstRead()
    @State private var error = ""
    @State private var busy = false
    @State private var stopping = false
    @State private var adding = false
    @State private var summaryHeight: CGFloat?
    @State private var removing: DSwarmMember?
    private var state: String { board.room.state.isEmpty ? "active" : board.room.state }
    private var projectRoute: DProjectRoute? { client.projectRoute(board.room.project) }

    private var summary: some View {
        VStack(spacing: 0) {
            chips
            DLine()
            if let sync = board.room.sync { syncStrip(sync); DLine() }
            head
        }
    }

    var body: some View {
        GeometryReader { bounds in
            VStack(spacing: 0) {
                // Keep long goals and cross-machine diagnostics accessible even with the keyboard up.
                ScrollView {
                    summary.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { summaryHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize, axes: .vertical)
                .frame(height: summaryHeight.map { min($0, bounds.size.height * 0.38) })
                DLine()
                feed
                if !Swarm.ended(state) { DLine(); composer.layoutPriority(1) }
            }
        }
        .background(BackplaneDesign.background)
        .dataBar(
            board.room.name.isEmpty ? route.name : board.room.name,
            subtitle: projectRoute?.title,
            onSubtitleTap: projectRoute.flatMap { r in onOpenProject.map { open in { open(r) } } },
            subtitleId: "data.swarm.project"
        )
        // the swarm's room has its own shell (`room:<id>`, in the swarm's project folder): Run in terminal and the bar's Terminal
        .environment(\.runInTerminal, dRunIn(client, chat: ChatTerm.key(room: route.id), title: route.name))
        .toolbar { ToolbarItem(placement: .topBarTrailing) { DChatTermButton(client: client, chat: ChatTerm.key(room: route.id), title: route.name) } }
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
    }

    /// The members, side by side: colour, name, state; a tap opens the member's thread, a long press offers Remove.
    private var chips: some View {
        let edit = Swarm.canEditMembers(state, count: board.members.filter { $0.state != "removed" }.count)
        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(board.members) { m in
                    NavigationLink(value: m.thread) {
                        HStack(spacing: 6) {
                            Rectangle().fill(dSwarmColor(m.color)).frame(width: 4, height: 18)
                            Text(m.name).dmono(12, bold: true).foregroundStyle(m.state == "removed" ? BackplaneDesign.faint : BackplaneDesign.text).lineLimit(1)
                            DSwarmMachineBadge(machine: m.machine, off: !m.reachSay.isEmpty)
                            if !m.reachSay.isEmpty { Text(streamed(m.reachSay)).dmono(10).foregroundStyle(BackplaneDesign.warn).lineLimit(1) }
                            DDot(color: dMemberDot(m.state), size: 7)
                        }.padding(.horizontal, 8).frame(minHeight: 44).dbox(fill: BackplaneDesign.panel)
                    }
                    .buttonStyle(.plain).disabled(m.thread.isEmpty)
                    .accessibilityLabel(streamed((m.about.isEmpty ? m.name : m.about) + ", " + Tr.t(m.state))).accessibilityIdentifier("data.swarm.member." + m.name)
                    .contextMenu {
                        // one elsewhere: its machine, the link's state and when it was last heard, as the hub says it
                        if !m.about.isEmpty { Text(streamed(m.about)) }
                        if edit.remove && !m.thread.isEmpty && m.state != "removed" { Button(Tr.t("Remove"), systemImage: "minus.circle", role: .destructive) { removing = m } }
                    }
                }
                if edit.add {
                    Button { adding = true } label: { Image(systemName: "plus").font(.system(size: 13)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).dbox(fill: BackplaneDesign.panel) }
                        .buttonStyle(.plain).accessibilityLabel(Tr.k("ios.swarm.add")).accessibilityIdentifier("data.swarm.add")
                }
            }.padding(.horizontal, 10).padding(.vertical, 8)
        }.background(BackplaneDesign.panel)
    }

    /// A swarm across machines: where it runs and how each machine answers, then what is wrong or was just put right, in the hub's words. Both lines
    /// wrap: a long machine name is never cut.
    private func syncStrip(_ sync: DSwarmSync) -> some View {
        HStack(alignment: .top, spacing: 8) {
            DDot(color: sync.state == "live" ? BackplaneDesign.ok : sync.state == "reconnecting" ? BackplaneDesign.warn : BackplaneDesign.bad, size: 7).padding(.top, 4)
            VStack(alignment: .leading, spacing: 2) {
                Text(streamed(sync.title)).dmono(11).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("data.swarm.sync.title")
                if !sync.say.isEmpty {
                    Text(streamed(sync.say)).dmono(11).foregroundStyle(sync.tone == "warn" ? BackplaneDesign.warn : sync.tone == "ok" ? BackplaneDesign.ok : BackplaneDesign.dim)
                        .fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("data.swarm.sync.say")
                }
            }
        }.padding(.horizontal, 12).padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading).background(BackplaneDesign.panel).accessibilityIdentifier("data.swarm.sync")
    }

    /// The goal, the state (with why it paused) and Pause/Resume and Stop.
    private var head: some View {
        VStack(alignment: .leading, spacing: 6) {
            if !board.room.goal.isEmpty { Text(board.room.goal).dmono(13).foregroundStyle(BackplaneDesign.text).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("data.swarm.goal") }
            HStack(spacing: 8) {
                DDot(color: state == "active" ? BackplaneDesign.ok : state == "paused" ? BackplaneDesign.warn : BackplaneDesign.faint, size: 7)
                Text(board.room.reason.isEmpty ? Tr.t(state) : Tr.t(state) + " · " + Tr.t(board.room.reason)).dmono(12).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("data.swarm.state")
                Spacer(minLength: 4)
                ForEach(Swarm.actions(state), id: \.self) { a in
                    Button(streamed(Tr.t(a == "pause" ? "Pause" : a == "resume" ? "Resume" : "Stop"))) { if a == "stop" { stopping = true } else { act(a) } }
                        .buttonStyle(DButton(danger: a == "stop")).disabled(busy).accessibilityIdentifier("data.swarm.act." + a)
                }
            }
            if !error.isEmpty { Text(Tr.t(error)).dmono(12).foregroundStyle(BackplaneDesign.bad) }
        }.padding(.horizontal, 12).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading).background(BackplaneDesign.panel)
    }

    private var feed: some View {
        ChatFeed(items: board.posts, tag: "swarm") {
                LazyVStack(alignment: .leading, spacing: 8) {
                    if !firstRead.problem.isEmpty {
                        Text(Tr.t(firstRead.problem)).dmono(12).foregroundStyle(BackplaneDesign.bad)
                        Button(Tr.t("Retry")) { Task { await read(all: true) } }.buttonStyle(DButton())
                    } else if !firstRead.loaded {
                        DLoading(text: Tr.t(client.conn == .online ? "Loading the thread…" : "Connecting to the hub…"))
                    }
                    ForEach(board.posts) { p in DataSwarmPost(post: p, claims: board.claims, authorOff: Swarm.off(p, board.members), hubHasCopy: client.has("copy"), allowRelativePaths: !board.room.project.isEmpty, project: board.room.project).id(p.id) }
                }.padding(.horizontal, 12).padding(.vertical, 10)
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

/// One post of the board: the member's colour, its tags, a claim's files (marked while a peer's lock keeps it waiting); the hub's own posts grey, a held one dimmed,
/// a synthesis in a box of its own.
struct DataSwarmPost: View {
    let post: DSwarmPost
    let claims: [DSwarmClaim]
    var authorOff = false    // its author's machine does not answer now
    var hubHasCopy = false   // feature copy: the post's `copy` is the hub's whole list
    var allowRelativePaths = false
    var project = ""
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
                HStack {
                    Spacer(minLength: 32)
                    VStack(alignment: .trailing, spacing: 3) {
                        VStack(alignment: .leading, spacing: 6) {
                            DataMarkdown(text: post.text, thread: post.thread, entry: post.id, images: post.images, copy: Copyable.list(post.copy, hubHasCopy: hubHasCopy), allowRelativePaths: allowRelativePaths, fillWidth: false, project: project, links: post.links, selecting: $selecting)
                            if !post.files.isEmpty { files }
                        }
                        .padding(.horizontal, 10).padding(.vertical, 8)
                        .dbox(fill: BackplaneDesign.raised, radius: DRadius.card)
                        .contextMenu { menu }
                        SwarmMetadata(alignment: .trailing) {
                            ForEach(Swarm.labels(post), id: \.self) { t in Text(Tr.t(t)).dmono(10).foregroundStyle(BackplaneDesign.dim).padding(.horizontal, 4).frame(minHeight: 16).dbox(fill: BackplaneDesign.raised) }
                            if !post.held.isEmpty { Text(Tr.ios_swarm_held(why: Tr.t(post.held))).dmono(10).foregroundStyle(BackplaneDesign.faint) }
                            if post.pending && !post.pendingSay.isEmpty { Text(post.pendingSay).dmono(10).foregroundStyle(BackplaneDesign.warn).accessibilityIdentifier("data.swarm.post.pending." + post.id) }
                            Text(dAgo(Swarm.ms(post.at))).dmono(10).foregroundStyle(BackplaneDesign.faint)
                        }.dChromeCap()
                    }
                }.padding(.vertical, 2).opacity(look == .held ? 0.5 : 1)
            } else {
                switch look {
                case .hub:
                    Text(post.text).dmono(11).foregroundStyle(BackplaneDesign.faint).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 2)
                case .synthesis:
                    VStack(alignment: .leading, spacing: 6) {
                        SwarmMetadata { DHeading(text: Tr.t("synthesis")); Text(who).dmono(11, bold: true).foregroundStyle(dSwarmColor(post.color)); DSwarmMachineBadge(machine: post.machine, off: authorOff) }
                        DataMarkdown(text: post.text, thread: post.thread, entry: post.id, images: post.images, copy: Copyable.list(post.copy, hubHasCopy: hubHasCopy), allowRelativePaths: allowRelativePaths, project: project, links: post.links, selecting: $selecting)
                    }.padding(12).frame(maxWidth: .infinity, alignment: .leading).dbox(BackplaneDesign.accent, fill: BackplaneDesign.panel, radius: DRadius.card).contentShape(Rectangle()).contextMenu { menu }.padding(.vertical, 8)
                default:
                    HStack(alignment: .top, spacing: 8) {
                        Rectangle().fill(dSwarmColor(post.color)).frame(width: 3)
                        VStack(alignment: .leading, spacing: 3) {
                            SwarmMetadata {
                                Text(who).dmono(11, bold: true).foregroundStyle(dSwarmColor(post.color))
                                DSwarmMachineBadge(machine: post.machine, off: authorOff)
                                ForEach(Swarm.labels(post), id: \.self) { t in Text(Tr.t(t)).dmono(10).foregroundStyle(BackplaneDesign.dim).padding(.horizontal, 4).frame(minHeight: 16).dbox(fill: BackplaneDesign.raised) }
                                Text(dAgo(Swarm.ms(post.at))).dmono(10).foregroundStyle(BackplaneDesign.faint)
                            }
                            DataMarkdown(text: post.text, thread: post.thread, entry: post.id, images: post.images, copy: Copyable.list(post.copy, hubHasCopy: hubHasCopy), allowRelativePaths: allowRelativePaths, project: project, links: post.links, selecting: $selecting)
                            if !post.files.isEmpty { files }
                            if !post.held.isEmpty { Text(Tr.ios_swarm_held(why: Tr.t(post.held))).dmono(10).foregroundStyle(BackplaneDesign.faint) }
                            if post.pending && !post.pendingSay.isEmpty { Text(post.pendingSay).dmono(10).foregroundStyle(BackplaneDesign.warn).accessibilityIdentifier("data.swarm.post.pending." + post.id) }
                        }
                    }.fixedSize(horizontal: false, vertical: true).contentShape(Rectangle()).contextMenu { menu }.opacity(look == .held ? 0.5 : 1)
                }
            }
        }.accessibilityIdentifier("data.swarm.post." + post.id)
    }
    private var who: String { post.from.isEmpty || (post.from == "you" && post.thread.isEmpty) ? Tr.t("you") : post.from }
    private var files: some View {
        let waiting = Swarm.waiting(post, claims), open = Swarm.open(post, claims)
        // a swarm across machines words the claim itself (whose it is, whom it waits for, a holder out of reach); one machine's shows only a wait
        let line = Swarm.claimLine(post, claims)
        return VStack(alignment: .leading, spacing: 3) {
            ForEach(post.files, id: \.self) { f in
                HStack(spacing: 6) {
                    Text(f).dmono(11).foregroundStyle(open ? BackplaneDesign.text : BackplaneDesign.faint).lineLimit(1).truncationMode(.head)
                    if waiting && line == nil { Text(Tr.t("waiting")).dmono(10, bold: true).foregroundStyle(BackplaneDesign.warn) }
                }.padding(.horizontal, 6).frame(minHeight: 22).dbox(waiting ? BackplaneDesign.warn : BackplaneDesign.line, fill: BackplaneDesign.panel)
            }
            if let line {
                Text(streamed(line.line)).dmono(10).foregroundStyle(line.off || waiting ? BackplaneDesign.warn : BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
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
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Menu {
                    ForEach(Swarm.providers(models), id: \.self) { p in Button(streamed(p)) { member.provider = p; member.model = "" } }
                } label: { pick(member.provider.isEmpty ? Tr.t("Provider") : member.provider, provider: member.provider) }.accessibilityIdentifier("data.swarm.member.provider.\(index)")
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
                    } label: { pick(modelLabel) }.accessibilityIdentifier("data.swarm.member.model.\(index)")
                }
                if let remove {
                    Button(action: remove) { Image(systemName: "minus").font(.system(size: 12)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).dbox(fill: BackplaneDesign.panel) }
                        .buttonStyle(.plain).accessibilityLabel(Tr.t("Remove")).accessibilityIdentifier("data.swarm.member.remove.\(index)")
                }
            }
            if !places.isEmpty {
                Menu {
                    ForEach(places) { p in Button(Swarm.placeLabel(p)) { member.machine = p.value }.disabled(!p.ok) }
                } label: { pick(Swarm.placeLabel(member.machine, places)) }.accessibilityIdentifier("data.swarm.member.machine.\(index)")
            }
            TextField(Tr.k("ios.swarm.role"), text: $member.role).dmono(12).textInputAutocapitalization(.never).autocorrectionDisabled().padding(.horizontal, 8).frame(minHeight: 44).dbox()
                .accessibilityIdentifier("data.swarm.member.role.\(index)")
        }
    }
    private func pick(_ s: String, provider: String = "") -> some View {
        HStack(spacing: 4) {
            if !provider.isEmpty { ProviderMark(provider: provider, size: 13) }
            Text(s).dmono(12).foregroundStyle(BackplaneDesign.text).lineLimit(2).truncationMode(.middle); Spacer(minLength: 0); Image(systemName: "chevron.down").font(.system(size: 9)).foregroundStyle(BackplaneDesign.dim)
        }
            .padding(.horizontal, 8).frame(maxWidth: .infinity, minHeight: 44).dbox(fill: BackplaneDesign.panel)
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
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(Tr.t("Model")).dui(17, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                Spacer()
                Button(Tr.t("Done")) { dismiss() }.frame(minWidth: 44, minHeight: 44).fixedSize(horizontal: true, vertical: false).dui(16, weight: .semibold).foregroundStyle(BackplaneDesign.accent).accessibilityIdentifier("data.swarm.model.done")
            }.padding(.horizontal, 16).frame(height: 52)
            DLine()
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").font(.system(size: 13)).foregroundStyle(BackplaneDesign.faint)
                TextField(Tr.k("gpui.search.models"), text: $query)
                    .dmono(14)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .accessibilityIdentifier("data.swarm.model.search")
                if !query.isEmpty {
                    Button { query = "" } label: {
                        Image(systemName: "xmark.circle.fill").font(.system(size: 14)).foregroundStyle(BackplaneDesign.faint)
                    }.buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 12).frame(minHeight: 44).dbox()
            .padding(.horizontal, 16).padding(.vertical, 8)
            DLine()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if showDefault {
                        Button { selected = ""; dismiss() } label: {
                            HStack {
                                Text(Tr.t("Default")).dui(16).foregroundStyle(BackplaneDesign.text)
                                Spacer()
                                if selected.isEmpty { Image(systemName: "checkmark").font(.system(size: 14, weight: .semibold)).foregroundStyle(BackplaneDesign.accent) }
                            }.padding(.horizontal, 16).padding(.vertical, 10).frame(minHeight: 44).contentShape(Rectangle())
                        }.buttonStyle(.plain).accessibilityIdentifier("data.swarm.pick.model.default")
                    }
                    ForEach(filtered, id: \.value) { m in
                        Button { selected = m.value; dismiss() } label: {
                            HStack(spacing: 8) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(streamed(m.label)).dui(16).foregroundStyle(m.ok ? BackplaneDesign.text : BackplaneDesign.faint)
                                    if m.label != m.value { Text(verbatim: streamed(m.value)).dmono(12).foregroundStyle(BackplaneDesign.faint) }
                                    if !m.ok, !m.why.isEmpty { Text(Tr.t(m.why)).dui(12).foregroundStyle(BackplaneDesign.faint) }
                                }
                                Spacer(minLength: 8)
                                if selected == m.value { Image(systemName: "checkmark").font(.system(size: 14, weight: .semibold)).foregroundStyle(BackplaneDesign.accent) }
                            }.padding(.horizontal, 16).padding(.vertical, 8).frame(minHeight: 44).contentShape(Rectangle())
                        }.buttonStyle(.plain).disabled(!m.ok).accessibilityIdentifier("data.swarm.pick.model.\(m.value)")
                    }
                    if !showDefault && filtered.isEmpty {
                        Text(Tr.t("Nothing matches")).dui(13).foregroundStyle(BackplaneDesign.faint).padding(.horizontal, 16).padding(.vertical, 12)
                    }
                }.padding(.bottom, 16)
            }
        }
        .background(BackplaneDesign.panel)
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
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(Tr.k("ios.swarm.new")).dui(18, weight: .semibold)
                        if let o = owner { Text(o.title).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(2) }
                    }
                    Spacer()
                    Button(Tr.t("Cancel")) { dismiss() }.frame(minWidth: 44, minHeight: 44).fixedSize(horizontal: true, vertical: false).dmono(13).foregroundStyle(BackplaneDesign.dim)
                }
                TextField(Tr.k("ios.swarm.topic"), text: $topic).dmono(13).padding(.horizontal, 10).frame(minHeight: 44).dbox(BackplaneDesign.accent).accessibilityIdentifier("data.swarm.new.topic")
                TextField(Tr.k("ios.swarm.goal"), text: $goal, axis: .vertical).dmono(13).lineLimit(1...3).padding(10).frame(minHeight: 44).dbox().accessibilityIdentifier("data.swarm.new.goal")
                TextField(Tr.k("ios.swarm.seed"), text: $seed, axis: .vertical).dmono(13).lineLimit(3...8).padding(10).dbox().accessibilityIdentifier("data.swarm.new.seed")
                DHeading(text: Tr.t("Members")).padding(.top, 4)
                if !modelProblem.isEmpty {
                    Text(Tr.t(modelProblem)).dmono(12).foregroundStyle(BackplaneDesign.bad)
                    Button(Tr.t("Retry")) { modelAttempt += 1 }.buttonStyle(DButton())
                }
                ForEach($members) { $m in
                    let i = members.firstIndex { $0.id == m.id } ?? 0, id = m.id
                    DataSwarmMemberRow(member: $m, models: models, places: client.swarmPlaces, index: i, remove: members.count > Swarm.minMembers ? { members.removeAll { $0.id == id } } : nil)
                    if i < members.count - 1 { DLine() }
                }
                if members.count < Swarm.maxMembers {
                    Button(Tr.k("ios.swarm.add")) { members.append(Swarm.draft(models)) }.buttonStyle(DButton()).accessibilityIdentifier("data.swarm.new.add")
                }
                if !error.isEmpty { Text(Tr.t(error)).dmono(12).foregroundStyle(BackplaneDesign.bad) }
                HStack {
                    Spacer()
                    Button(streamed(Tr.t(busy ? "Starting…" : "Start"))) { Task { await start() } }.buttonStyle(DButton(primary: true))
                        .disabled(busy || !Swarm.canCreate(topic: topic, members: members)).accessibilityIdentifier("data.swarm.new.start")
                }
            }.padding(14)
        }
        .background(BackplaneDesign.panel)
        .presentationDetents([.large]).dataSheet()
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
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(Tr.k("ios.swarm.add")).dmono(14, bold: true); Spacer()
                    Button(Tr.t("Cancel")) { dismiss() }.frame(minWidth: 44, minHeight: 44).fixedSize(horizontal: true, vertical: false).dmono(13).foregroundStyle(BackplaneDesign.dim)
                }
                DataSwarmMemberRow(member: $member, models: models, places: places, index: 0, remove: nil)
                if !modelProblem.isEmpty {
                    Text(Tr.t(modelProblem)).dmono(12).foregroundStyle(BackplaneDesign.bad)
                    Button(Tr.t("Retry")) { modelAttempt += 1 }.buttonStyle(DButton())
                }
                if !error.isEmpty { Text(Tr.t(error)).dmono(12).foregroundStyle(BackplaneDesign.bad) }
                HStack {
                    Spacer()
                    Button(Tr.t("Add")) { Task { await add() } }.buttonStyle(DButton(primary: true)).disabled(busy || member.provider.isEmpty).accessibilityIdentifier("data.swarm.add.go")
                }
            }.padding(14)
        }
        .background(BackplaneDesign.panel)
        .presentationDetents([.medium, .large]).dataSheet()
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

/// Both kinds of room use the thread photo preparation and preview controls.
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

    var body: some View {
        @Bindable var posting = posting
        VStack(spacing: 6) {
            if let post = posting.post { outgoing(post) }
            if !notice.isEmpty { Text(notice).dmono(12).foregroundStyle(BackplaneDesign.bad) }
            DataPendingPics(pending: $posting.images)
            HStack(alignment: .bottom, spacing: 8) {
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
                    Image(systemName: "paperclip").frame(width: 44, height: 44).dbox(fill: BackplaneDesign.panel)
                }
                .disabled(posting.images.count >= 4).accessibilityLabel(Tr.t("Attach pictures")).accessibilityIdentifier("data.\(tag).attach")
                TextField(hint, text: $posting.draft, axis: .vertical).dmono(13).lineLimit(1...6).padding(10).frame(minHeight: 44).dbox(BackplaneDesign.accent)
                    .accessibilityIdentifier("data.\(tag).composer")
                Button(Tr.t("Post")) { if let post = posting.begin() { go(post) } }.buttonStyle(DButton(primary: true)).layoutPriority(1)
                    .disabled(posting.post != nil || !Swarm.canPost(posting.draft, images: posting.images.count))
                    .accessibilityIdentifier(tag == "room" ? "data.room.post" : "data.swarm.send")
            }
        }
        .padding(.horizontal, 10).padding(.vertical, 4).chatSurface(BackplaneDesign.panel).disabled(busy)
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
        HStack(alignment: .top, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                if !post.text.isEmpty { Text(verbatim: streamed(post.text)).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(2) }
                if !post.images.isEmpty { Label(String(post.images.count), systemImage: "photo").dui(12).foregroundStyle(BackplaneDesign.dim) }
                if posting.sending {
                    Text(Tr.k("native.thread.sending")).dui(12).foregroundStyle(BackplaneDesign.faint).accessibilityIdentifier("data.\(tag).sending")
                } else {
                    Text(posting.error.isEmpty ? Tr.k("surface.not.sent") : streamed(Tr.t(posting.error))).dui(12).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("data.\(tag).unsent")
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
            if !posting.sending {
                Button(Tr.t("Retry")) { if let post = posting.retry() { go(post) } }.buttonStyle(DButton(compact: true)).accessibilityIdentifier("data.\(tag).retry")
                Button(Tr.t("Remove")) { posting.remove() }.buttonStyle(DButton(compact: true)).accessibilityIdentifier("data.\(tag).remove")
            }
        }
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
