import SwiftUI

/// Redesigned Project Page built on DesignKit: inset grouped list on Kit.ground,
/// clean Kit.well viewer rail pills (no grey 1 px outlines), high-contrast path & goal card,
/// KitSectionHeader thread sections, and 100% parity with DataProjectPageView.
struct HomeProjectPageView: View {
    let client: DataClient
    let route: DProjectRoute
    @Binding var path: NavigationPath
    var onNew: (String) -> Void = { _ in }

    private var project: DProject? { client.projects.first { !$0.key.isEmpty && $0.key == route.key } }
    @State private var read = ProjectPageRead<DProjectPage>()
    private var page: DProjectPage? { read.page }
    @State private var done = false
    @State private var buy: DBuy?
    @State private var buyAsk: DBuy?
    @State private var buying = false
    @State private var buyFailed = ""
    @State private var older = false
    @State private var card: DProjectCard?
    @State private var whole = false
    @State private var readme: String?
    @State private var boards: [String] = []
    @State private var projectRail = ProjectRailState()
    @State private var ensuringTab = ""

    private var hasProjectRail: Bool { client.has("rail") && client.has("rail.project") }
    private var hasGerbers: Bool { client.has("gerbers") }

    var body: some View {
        projectList
            .navigationTitle(streamed(route.title))
            .navigationBarTitleDisplayMode(.large)
            .toolbar { toolbarItems }
            .confirmationDialog(Tr.ios_buy_ask(project: route.title), isPresented: Binding(get: { buyAsk != nil }, set: { if !$0 { buyAsk = nil } }), titleVisibility: .visible) {
                Button(Tr.t("Buy it")) { if let b = buyAsk { startBuy(b) } }
                    .accessibilityIdentifier("data.project.page.buy.confirm")
                Button(Tr.t("Cancel"), role: .cancel) {}
            }
            .task { await client.visitProject(route.key); await load() }
            .task(id: "\(project?.id ?? "")|\(client.conn == .online)") { await loadMetadata() }
            .task(id: "\(project?.id ?? "")|\(client.conn == .online)|\(hasProjectRail)|\(page?.sections.count ?? -1)") { await loadProjectRail() }
    }

    private var projectList: some View {
        List {
            if let p = project {
                overviewSection(p)
            }

            if !buyFailed.isEmpty {
                Section {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                        Image(systemName: KitStatus.failed.symbol)
                            .foregroundStyle(Kit.bad)
                        Text(verbatim: buyFailed)
                            .font(Kit.TypeRole.detail)
                            .foregroundStyle(Kit.bad)
                    }
                    .padding(.vertical, Kit.Space.small)
                    .kitListRow()
                }
            }

            if read.failed {
                Section {
                    Button(Tr.k("tools.retry")) { Task { await load() } }
                        .buttonStyle(.kitTinted)
                        .padding(.vertical, Kit.Space.small)
                        .kitListRow()
                }
            }

            if let page {
                roomsSection(page)
                threadSections(page)
                notesSection
            } else if !read.failed {
                Section {
                    DLoading(text: Tr.t("Loading…"))
                        .kitListRow()
                }
            }
        }
        .kitList()
        .refreshable { await load() }
    }

    @ToolbarContentBuilder private var toolbarItems: some ToolbarContent {
        if let b = buy {
            ToolbarItem(placement: .topBarTrailing) {
                KitIconButton(symbol: "cart", label: streamed(Tr.t(b.label)), tint: Kit.secondary) {
                    buyAsk = b
                }
                .disabled(buying)
                .accessibilityIdentifier("data.project.page.buy")
            }
        }
        if let p = project {
            ToolbarItem(placement: .topBarTrailing) {
                KitIconButton(symbol: "plus", label: Tr.t("New thread"), tint: Kit.accent) {
                    onNew(p.id)
                }
                .accessibilityIdentifier("data.project.page.new")
            }
        }
    }

    // MARK: Overview & Viewer Rail

    @ViewBuilder private func overviewSection(_ p: DProject) -> some View {
        let railStrip = projectRail.strip(hasRail: hasProjectRail, gerbersSupported: hasGerbers, hasBoards: !(card?.boards.isEmpty ?? true))
        Section {
            VStack(alignment: .leading, spacing: Kit.Space.medium) {
                if !p.root.isEmpty || !p.gone {
                    HStack(alignment: .center, spacing: Kit.Space.small) {
                        if !p.root.isEmpty {
                            Text(verbatim: streamed(p.root))
                                .font(.caption.monospaced())
                                .foregroundStyle(Kit.secondary)
                                .lineLimit(2)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .accessibilityIdentifier("data.project.page.path")
                        } else {
                            Spacer(minLength: 0)
                        }
                        if !p.gone {
                            EditorMenu(client: client, thread: "project-home-" + p.id, path: "")
                        }
                    }
                }

                if p.gone {
                    KitStatusLabel(status: .failed, word: Tr.k("android.project.gone"))
                        .accessibilityIdentifier("data.project.page.gone")
                }

                if let c = card, !c.goal.isEmpty || !c.boards.isEmpty || c.leadDays > 0 || !c.estimateWarnings.isEmpty {
                    Button { whole.toggle() } label: {
                        VStack(alignment: .leading, spacing: Kit.Space.tight) {
                            if !c.goal.isEmpty {
                                Text(verbatim: c.goal)
                                    .font(Kit.TypeRole.detail)
                                    .foregroundStyle(Kit.ink)
                                    .lineLimit(whole ? 20 : 2)
                                    .multilineTextAlignment(.leading)
                            }
                            if !c.boards.isEmpty {
                                Text(verbatim: Tr.t("Boards") + " · " + c.boards.joined(separator: " · "))
                                    .font(Kit.TypeRole.meta)
                                    .foregroundStyle(Kit.secondary)
                                    .lineLimit(2)
                            }
                            if c.leadDays > 0 {
                                Text(Tr.order_lead_days(days: c.leadDays))
                                    .font(Kit.TypeRole.meta)
                                    .foregroundStyle(Kit.secondary)
                                    .accessibilityIdentifier("data.project.page.lead")
                            }
                            if !c.estimateWarnings.isEmpty {
                                Text(Tr.order_estimate_warnings(warnings: c.estimateWarnings))
                                    .font(Kit.TypeRole.meta)
                                    .foregroundStyle(Kit.warn)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .accessibilityIdentifier("data.project.page.warnings")
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .kitAnimation(Kit.Motion.quick, value: whole)
                    .accessibilityIdentifier("data.project.page.card")
                }

                if !railStrip.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: Kit.Space.small) {
                            ForEach(Array(railStrip.enumerated()), id: \.element.id) { idx, item in
                                if idx > 0 && !item.group.isEmpty && !railStrip[idx - 1].group.isEmpty && item.group != railStrip[idx - 1].group {
                                    Rectangle()
                                        .fill(Kit.hairline)
                                        .frame(width: 1, height: 18)
                                }
                                railPill(item: item, project: p)
                            }
                        }
                    }
                }
            }
            .padding(.vertical, Kit.Space.medium)
            .kitListRow()

            if boards.count > 1 {
                ForEach(boards, id: \.self) { b in
                    Button { path.append(DViewerRoute(id: "project-home-" + p.id, file: b)) } label: {
                        HStack(spacing: Kit.Space.small) {
                            Image(systemName: "cpu")
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(Kit.secondary)
                            Text(verbatim: streamed(b))
                                .font(.footnote.monospaced())
                                .foregroundStyle(Kit.ink)
                                .lineLimit(2)
                                .multilineTextAlignment(.leading)
                            Spacer(minLength: 0)
                            Image(systemName: "chevron.right")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(Kit.tertiary)
                        }
                        .frame(minHeight: Kit.touch)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("data.project.page.board")
                    .kitListRow()
                }
            }
        }
    }

    private func railPill(item: DViewerRailTab, project p: DProject) -> some View {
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
            HStack(spacing: Kit.Space.tight + Kit.Space.hair) {
                Text(Tr.t(item.label.isEmpty ? item.tab : item.label))
                    .font(Kit.TypeRole.detail.weight(.semibold))
                    .lineLimit(1)
                    .fixedSize()
                    .foregroundStyle(item.disabled ? Kit.tertiary : Kit.ink)
                if let badge = item.badge {
                    DViewerRailBadgeView(badge: badge)
                }
            }
            .padding(.horizontal, Kit.Space.gutter - Kit.Space.hair)
            .frame(minHeight: Kit.touch)
            .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(item.disabled || !ensuringTab.isEmpty)
        .accessibilityIdentifier("data.project.page.tool.\(item.tab)")
    }

    // MARK: Rooms, Threads & Notes

    @ViewBuilder private func roomsSection(_ page: DProjectPage) -> some View {
        if !page.rooms.isEmpty {
            Section {
                ForEach(page.rooms) { r in
                    DataRoomRow(room: r, indent: 0) { path.append(r) }
                        .kitListRow()
                }
            } header: {
                KitSectionHeader(title: Tr.t("Rooms"), count: page.rooms.count)
            }
        }
    }

    @ViewBuilder private func threadSections(_ page: DProjectPage) -> some View {
        let visible = page.sections.filter { !$0.rows.isEmpty || ($0.fold && $0.count > 0) }
        if visible.isEmpty {
            Section {
                Text(Tr.t("No threads"))
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.secondary)
                    .padding(.vertical, Kit.Space.medium)
                    .kitListRow()
            }
        } else {
            ForEach(visible) { s in
                Section {
                    ForEach(s.rows) { r in
                        if let room = r.swarmRoom, let n = r.need {
                            DataSwarmNeedRow(client: client, r: r, need: n, room: room, openRoom: { path.append(DSwarmRoute(id: room, name: r.title)) }, openThread: { path.append($0) }) { await load() }
                                .kitListRow()
                        } else {
                            DataSectionThread(r: r, indent: 0) { nav in
                                if let room = r.swarmRoom { path.append(DSwarmRoute(id: room, name: r.title)) }
                                else { path.append(nav) }
                            }
                            .farHide(r, client) { await load() }
                            .rowSwipes(r, client) { await load() }
                            .kitListRow()
                        }
                    }
                } header: {
                    if s.fold {
                        KitSectionHeader(title: SidebarText.section(s.title, id: s.id), count: s.count) {
                            Button {
                                if s.toggle == "page-older" { older = !s.open } else { done = !s.open }
                                Task { await load() }
                            } label: {
                                Image(systemName: s.open ? "chevron.down" : "chevron.right")
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(Kit.secondary)
                                    .frame(minWidth: Kit.touch, minHeight: Kit.touch)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(Tr.t(s.open ? "Hide" : "Show"))
                            .accessibilityIdentifier("data.section." + s.id)
                        }
                    } else {
                        KitSectionHeader(title: SidebarText.section(s.title, id: s.id), count: s.count)
                            .accessibilityIdentifier("data.section." + s.id)
                    }
                }
            }
        }
    }

    @ViewBuilder private var notesSection: some View {
        if let p = project, readme != nil || client.has("projecthome") {
            Section {
                if let r = readme {
                    DataProjectNote(title: Tr.k("gpui.readme"), tag: "readme", empty: "", project: p.id) { r }
                        .kitListRow()
                }
                if client.has("projecthome") {
                    DataProjectNote(title: Tr.k("gpui.goal.notes"), tag: "goal", empty: Tr.k("gpui.no.goal.yet.ask.an"), project: p.id, online: client.conn == .online) {
                        try await client.projectIntent(p.id)
                    }
                    .id(p.id)
                    .kitListRow()
                }
            }
        }
    }

    // MARK: data loading & actions

    private func loadMetadata() async {
        guard client.conn == .online, let p = project else { return }
        buy = await client.buyOfProject(p.id)
        card = await client.projectCard(p.id)
        readme = (await client.fileBytes("project-home-" + p.id, "README.md")).flatMap { String(data: $0, encoding: .utf8) }
        boards = await client.projectBoards(p.id)
    }

    private func loadProjectRail() async {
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

    private func startBuy(_ b: DBuy) {
        guard !buying else { return }
        buying = true
        buyFailed = ""
        Task {
            do {
                let t = try await client.buy(b.thread)
                if !t.isEmpty { client.linkTarget = DLinkTarget(kind: .thread, id: t) }
            } catch {
                buyFailed = error.localizedDescription
            }
            buying = false
        }
    }

    private func load() async {
        let request = read.begin()
        do {
            let reply = try await client.projectPage(route.key, done: done, older: older)
            read.finish(request, reply)
        } catch {
            read.fail(request)
        }
    }
}
