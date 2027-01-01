import SwiftUI

/// Redesigned Search results built on DesignKit: instant local matches while the hub responds,
/// tappable project rows (fixing dead project labels), scope pills with >= 44 pt targets,
/// high-contrast typography, and preserved accessibility IDs.
struct HomeSearchResultsView: View {
    let client: DataClient
    let query: String
    let openThread: (String) -> Void
    var openProject: ((DProjectRoute) -> Void)? = nil
    var openAt: (DThreadAt) -> Void = { _ in }

    @State private var scope: HomeSearchScope = .all
    @State private var serverState: HomeSearchResultsState?
    @State private var answeredQuery: String?

    private var normalizedQuery: String { HomeSearchModel.normalize(query) }

    private var activeState: HomeSearchResultsState {
        if let serverState, answeredQuery == query {
            return serverState
        }
        return HomeSearchModel.instantLocal(
            query: normalizedQuery,
            projects: client.projects,
            threads: client.threads
        )
    }

    private var shown: HomeSearchResultsState { activeState.filtered(by: scope) }

    private var showScopeBar: Bool {
        let nonEmptyKinds = [
            activeState.projects.isEmpty ? 0 : 1,
            activeState.allThreadCount == 0 ? 0 : 1,
            activeState.messages.isEmpty ? 0 : 1,
        ].reduce(0, +)
        return nonEmptyKinds > 1 || scope != .all
    }

    var body: some View {
        List {
            if showScopeBar {
                Section {
                    scopeStrip
                        .listRowBackground(Color.clear)
                        .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0))
                        .listRowSeparator(.hidden)
                }
            }

            if answeredQuery == query, shown.isEmpty {
                Section {
                    Text(Tr.ios_search_none(query: normalizedQuery))
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, Kit.Space.small)
                        .kitListRow()
                }
            } else if answeredQuery != query, activeState.isEmpty {
                Section {
                    ProgressView()
                        .frame(maxWidth: .infinity, minHeight: Kit.touch)
                        .kitListRow()
                }
            }

            if !shown.projects.isEmpty {
                Section {
                    ForEach(shown.projects) { p in
                        projectRow(p)
                            .kitListRow()
                            .accessibilityIdentifier("data.search.project." + p.id)
                    }
                } header: {
                    KitSectionHeader(title: Tr.t("Projects"), count: shown.projects.count)
                }
            }

            if !shown.threads.isEmpty {
                Section {
                    ForEach(shown.threads) { t in
                        threadRow(t)
                            .kitListRow()
                            .accessibilityIdentifier("data.search.thread." + t.id)
                    }
                } header: {
                    KitSectionHeader(title: Tr.t("Threads"), count: shown.threads.count)
                }
            }

            if !shown.history.isEmpty {
                Section {
                    ForEach(shown.history) { t in
                        threadRow(t)
                            .kitListRow()
                            .accessibilityIdentifier("data.search.thread." + t.id)
                    }
                } header: {
                    KitSectionHeader(title: Tr.t("Chats with no project"), count: shown.history.count)
                        .accessibilityIdentifier("data.search.history")
                }
            }

            if !shown.messages.isEmpty {
                Section {
                    ForEach(shown.messages) { hit in
                        messageRow(hit)
                            .kitListRow()
                            .accessibilityIdentifier("data.search.message." + hit.thread + "." + hit.msg)
                    }
                } header: {
                    KitSectionHeader(title: Tr.k("ios.search.messages"), count: shown.messages.count)
                        .accessibilityIdentifier("data.search.messages")
                }
            }
        }
        .kitList()
        .kitHaptic(.pick, trigger: scope)
        .onChange(of: query) { _, _ in
            if scope != .all && activeState.count(for: scope) == 0 {
                scope = .all
            }
        }
        .task(id: query) {
            let trimmed = HomeSearchModel.normalize(query)
            guard !trimmed.isEmpty else {
                answeredQuery = query
                serverState = .empty
                return
            }
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled else { return }
            let requested = query
            let page = await client.search(requested)
            guard ConnectLifecycle.acceptsSearch(requested, current: query, cancelled: Task.isCancelled) else { return }
            answeredQuery = requested
            serverState = page.map { HomeSearchModel.fromServer($0, projects: client.projects) } ?? .empty
        }
    }

    private var scopeStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: Kit.Space.small) {
                ForEach(HomeSearchScope.allCases) { item in
                    let count = activeState.count(for: item)
                    if item == .all || count > 0 || scope == item {
                        scopeChip(item, count: count)
                    }
                }
            }
            .padding(.horizontal, Kit.Space.hair)
        }
    }

    private func scopeChip(_ item: HomeSearchScope, count: Int) -> some View {
        let selected = scope == item
        return Button {
            scope = item
        } label: {
            HStack(spacing: Kit.Space.tight) {
                Text(verbatim: scopeLabel(item))
                    .font(Kit.TypeRole.detail.weight(selected ? .semibold : .medium))
                if count > 0 {
                    Text(verbatim: "\(count)")
                        .font(Kit.TypeRole.meta)
                        .monospacedDigit()
                        .opacity(selected ? 0.9 : 0.75)
                }
            }
            .foregroundStyle(selected ? Kit.onAccent : Kit.ink)
            .padding(.horizontal, Kit.Space.medium)
            .frame(minWidth: Kit.touch, minHeight: Kit.touch)
            .background(
                selected ? Kit.accentFill : Kit.card,
                in: Capsule(style: .continuous)
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("data.search.scope." + item.rawValue)
    }

    private func scopeLabel(_ item: HomeSearchScope) -> String {
        switch item {
        case .all: return Tr.t("All")
        case .projects: return Tr.t("Projects")
        case .threads: return Tr.t("Threads")
        case .messages: return Tr.k("ios.search.messages")
        }
    }

    @ViewBuilder
    private func projectRow(_ project: HomeSearchProjectHit) -> some View {
        let rowContent = KitRow(
            title: streamed(project.title),
            strong: project.waiting > 0,
            trailing: project.waiting > 0 ? "\(project.waiting)" : ""
        ) {
            Image(systemName: project.icon.isEmpty ? "folder.fill" : project.icon)
                .font(.body.weight(.medium))
                .foregroundStyle(Kit.good)
                .frame(width: 22)
                .accessibilityHidden(true)
        } detail: {
            if !project.subtitle.isEmpty {
                Text(verbatim: SidebarText.machineLine(project.subtitle))
            }
        }

        if let openProject, project.canOpen {
            Button {
                openProject(DProjectRoute(key: project.key, title: project.title))
            } label: {
                HStack(spacing: Kit.Space.small) {
                    rowContent
                    Image(systemName: "chevron.right")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Kit.tertiary)
                        .accessibilityHidden(true)
                }
            }
            .buttonStyle(KitRowPress())
        } else {
            rowContent
        }
    }

    private func threadRow(_ thread: HomeSearchThreadHit) -> some View {
        let status = statusFor(thread)
        let ago = dAgo(thread.updatedAt)
        let detailText = [thread.projectTitle, thread.preview]
            .filter { !$0.isEmpty }
            .joined(separator: " · ")

        return Button {
            openThread(thread.id)
        } label: {
            KitRow(
                title: streamed(thread.title),
                strong: status == .needs || status == .failed,
                trailing: ago
            ) {
                Image(systemName: status.symbol)
                    .font(.body.weight(.medium))
                    .foregroundStyle(status.color)
                    .frame(width: 22)
                    .accessibilityHidden(true)
            } detail: {
                if !detailText.isEmpty {
                    Text(verbatim: streamed(detailText))
                }
            }
        }
        .buttonStyle(KitRowPress())
    }

    private func messageRow(_ hit: DHit) -> some View {
        let meta = HomeSearchModel.messageMeta(
            role: hit.role,
            threadTitle: streamed(hit.title),
            projectTitle: streamed(hit.project),
            ago: dAgo(hit.at),
            youLabel: Tr.t("You"),
            agentLabel: Tr.t("Agent"),
            fallbackThread: Tr.t("Threads")
        )
        return Button {
            openAt(DThreadAt(id: hit.thread, msg: hit.msg))
        } label: {
            VStack(alignment: .leading, spacing: Kit.Space.tight) {
                highlightedSnippet(hit.text, query: normalizedQuery)
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .lineLimit(3)
                    .multilineTextAlignment(.leading)
                Text(verbatim: meta)
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.secondary)
                    .lineLimit(2)
            }
            .padding(.vertical, Kit.Space.small)
            .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(KitRowPress())
    }

    private func highlightedSnippet(_ text: String, query: String) -> Text {
        var out = Text(verbatim: "")
        for (run, match) in ThreadFind.spans(streamed(text), query) {
            out = out + (match ? Text(verbatim: run).bold().foregroundColor(Kit.accent) : Text(verbatim: run))
        }
        return out
    }

    private func statusFor(_ t: HomeSearchThreadHit) -> KitStatus {
        switch t.status {
        case "blocked": return .needs
        case "failed": return .failed
        case "stalled": return .waiting
        case "active", "working": return .running
        case "waiting", "monitoring": return .waiting
        case "finished": return .done
        default:
            switch t.state {
            case "asking": return .needs
            case "failed": return .failed
            case "working": return .running
            default: return .idle
            }
        }
    }
}

/// Reusable pill search field built on DesignKit for thumb-reachable bottom bars or top search chrome.
/// Auto-focuses on appear (`autoFocus`), always offers Cancel when `onCancel` is provided, and adapts
/// via `AnyLayout` (preserving `TextField` identity and focus) for narrow 184–200 pt Duo sidebars and AX sizes.
struct HomeSearchBar: View {
    @Binding var text: String
    var autoFocus: Bool = true
    var onCancel: (() -> Void)? = nil

    @Environment(\.dynamicTypeSize) private var typeSize
    @FocusState private var focused: Bool
    @State private var measuredWidth: CGFloat = 0

    private var compact: Bool { measuredWidth > 0 && measuredWidth < 240 }
    private var stacked: Bool { compact || typeSize.isAccessibilitySize }

    var body: some View {
        let container = stacked
            ? AnyLayout(VStackLayout(alignment: .trailing, spacing: Kit.Space.tight))
            : AnyLayout(HStackLayout(spacing: Kit.Space.small))

        container {
            HStack(spacing: compact ? Kit.Space.tight : Kit.Space.small) {
                if !compact {
                    Image(systemName: "magnifyingglass")
                        .font(.body.weight(.medium))
                        .foregroundStyle(Kit.secondary)
                        .accessibilityHidden(true)
                }

                TextField(compact ? Tr.t("Search") : Tr.k("ios.search.field"), text: $text)
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.search)
                    .focused($focused)
                    .frame(maxWidth: .infinity, minHeight: Kit.touch)
                    .accessibilityIdentifier("data.search")

                if !text.isEmpty {
                    KitIconButton(symbol: "xmark.circle.fill", label: Tr.t("Clear"), tint: Kit.secondary) {
                        text = ""
                    }
                    .accessibilityIdentifier(onCancel == nil ? "data.search.cancel" : "data.search.clear")
                }
            }
            .padding(.leading, compact ? Kit.Space.small + Kit.Space.hair : Kit.Space.medium)
            .padding(.trailing, text.isEmpty ? (compact ? Kit.Space.small + Kit.Space.hair : Kit.Space.medium) : Kit.Space.tight)
            .background(Kit.well, in: Capsule(style: .continuous))

            if let onCancel {
                Button(Tr.t("Cancel")) {
                    text = ""
                    focused = false
                    onCancel()
                }
                .buttonStyle(.kitPlain)
                .fixedSize()
                .accessibilityIdentifier("data.search.cancel")
            }
        }
        .background(
            GeometryReader { geo in
                Color.clear
                    .onAppear { measuredWidth = geo.size.width }
                    .onChange(of: geo.size.width) { _, w in measuredWidth = w }
            }
        )
        .onAppear {
            if autoFocus { focused = true }
        }
    }
}
