import SwiftUI

// The sidebar put away to a slim strip: beside a stacked viewer and thread on an upright, unfolded screen, and beside the panes when it is collapsed.
// What it holds is the sidebar's own, in the sidebar's order: open it, New, the uberbot, Search, Focus, the threads now in use, Settings.

struct DuoRail<NewMenu: View>: View {
    let client: DataClient
    var bub: DBot?
    var bubAsks = false
    /// "" on a hub without sections: there is no Focus to go to
    var focusTitle = ""
    var focusBadge = 0
    /// the open page: a thread's id, or a page's name with "@" before it (`@settings`)
    var selected = ""
    let expand: () -> Void
    let openBub: () -> Void
    let search: () -> Void
    let openFocus: () -> Void
    let openThread: (String) -> Void
    let openSettings: () -> Void
    /// One press on +; nil where + only opens its menu
    var newThread: (() -> Void)?
    @ViewBuilder var newMenu: () -> NewMenu
    @State private var order: [String] = []

    /// Those that need an answer, the pinned ones, then the latest. Bots and a swarm's members have rows of their own elsewhere.
    private var ranked: [DThread] {
        let bots = Set(client.bots.map(\.thread))
        func rank(_ t: DThread) -> Int { t.waiting > 0 || t.state == "asking" ? 0 : t.pinned ? 1 : 2 }
        return client.threads
            .filter { !$0.settled && !$0.archived && !$0.history && $0.parent.isEmpty && $0.swarm.isEmpty && !bots.contains($0.id) }
            .sorted { a, b in
                let x = rank(a), y = rank(b)
                if x != y { return x < y }
                return x == 1 && a.pinOrder != b.pinOrder ? a.pinOrder < b.pinOrder : a.updatedAt > b.updatedAt
            }
    }

    var body: some View {
        let all = ranked, byId = Dictionary(all.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        VStack(spacing: 2) {
            Button(action: expand) { symbol("sidebar.leading") }
                .accessibilityLabel(Tr.k("duo.sidebar.show")).accessibilityIdentifier("duo.rail.expand")
                .keyboardShortcut("s", modifiers: [.command, .control])
            if let newThread {
                NewPlus(start: newThread) { newMenu() } face: { symbol("plus", tint: BackplaneDesign.onAccent, fill: BackplaneDesign.accent) }.accessibilityIdentifier("duo.rail.new")
            } else {
                Menu { newMenu() } label: { symbol("plus", tint: BackplaneDesign.onAccent, fill: BackplaneDesign.accent) }
                    .accessibilityLabel(Tr.t("New")).accessibilityIdentifier("duo.rail.new")
            }
            if let b = bub {
                Button(action: openBub) {
                    cell(open: selected == b.thread) {
                        if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: 28, bouncing: bubAsks) }
                        else { Text(verbatim: "@").dmono(17, bold: true).foregroundStyle(BackplaneDesign.accent) }
                    }
                }.accessibilityLabel(streamed(b.name)).accessibilityAddTraits(selected == b.thread ? .isSelected : []).accessibilityIdentifier("duo.rail.bub")
            }
            Button(action: search) { symbol("magnifyingglass") }
                .disabled(!client.has("search")).opacity(client.has("search") ? 1 : 0.5)
                .accessibilityLabel(Tr.t("Search")).accessibilityIdentifier("duo.rail.search")
            if !focusTitle.isEmpty {
                Button(action: openFocus) {
                    symbol("scope").overlay(alignment: .topTrailing) {
                        if focusBadge > 0 {
                            Text(verbatim: focusBadge > 9 ? "9+" : "\(focusBadge)").font(.system(size: 10, weight: .bold, design: .monospaced))
                                .foregroundStyle(BackplaneDesign.background).padding(.horizontal, 4).frame(minWidth: 16, minHeight: 16)
                                .background(BackplaneDesign.bad, in: Capsule()).padding(2)
                        }
                    }
                }.accessibilityLabel(focusTitle).accessibilityValue(focusBadge > 0 ? "\(focusBadge)" : "").accessibilityIdentifier("duo.rail.focus")
            }
            DLine().padding(.horizontal, 10).padding(.vertical, 4)
            ScrollView(.vertical) {
                VStack(spacing: 2) {
                    ForEach(order.compactMap { byId[$0] }) { t in thread(t) }
                }
            }.scrollIndicators(.hidden).scrollBounceBehavior(.basedOnSize)
            Button(action: openSettings) { symbol("gearshape", open: selected == "@settings") }
                .accessibilityLabel(Tr.t("Settings")).accessibilityAddTraits(selected == "@settings" ? .isSelected : []).accessibilityIdentifier("duo.rail.settings")
        }
        .buttonStyle(.plain)
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(BackplaneDesign.panel.ignoresSafeArea())
        .overlay(alignment: .trailing) { Rectangle().fill(BackplaneDesign.line).frame(width: 1).ignoresSafeArea().allowsHitTesting(false) }
        // letters and symbols in a strip of a set width: past this size they would be cut, and the sidebar one press away grows in full
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .toolbar(.hidden, for: .navigationBar)
        .onChange(of: all.map(\.id), initial: true) { _, now in order = DuoRailOrder.merged(order, ranked: now, limit: 12) }
        .accessibilityElement(children: .contain).accessibilityIdentifier("duo.rail")
    }

    private func thread(_ t: DThread) -> some View {
        let open = selected == t.id, title = streamed(t.title)
        return Button { openThread(t.id) } label: {
            cell(open: open) {
                Text(verbatim: DuoRailOrder.initials(title)).font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(open ? BackplaneDesign.accentText : BackplaneDesign.dim)
                    .frame(width: 34, height: 34)
                    .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(alignment: .bottomTrailing) {
                        DStatusDot(thread: t, size: 8).padding(2).background(BackplaneDesign.panel, in: Circle()).offset(x: 4, y: 4)
                    }
            }
        }
        // two letters are a reminder, not a name: a long press says the whole of it
        .contextMenu { Section(title) { Button(Tr.t("Open")) { openThread(t.id) } } }
        .accessibilityLabel(title).accessibilityValue(Tr.t(dStatusWord(t))).accessibilityAddTraits(open ? .isSelected : [])
        .accessibilityIdentifier("duo.rail.thread.\(t.id)")
    }

    private func symbol(_ name: String, tint: Color? = nil, fill: Color = .clear, open: Bool = false) -> some View {
        cell(open: open) {
            Image(systemName: name).font(.system(size: 18, weight: .medium))
                .foregroundStyle(tint ?? (open ? BackplaneDesign.accent : BackplaneDesign.dim))
                .frame(width: 36, height: 36).background(fill, in: RoundedRectangle(cornerRadius: DRadius.control))
        }
    }
    private func cell<C: View>(open: Bool, @ViewBuilder _ content: () -> C) -> some View {
        content().frame(maxWidth: .infinity, minHeight: 44)
            .background(open ? BackplaneDesign.accent.opacity(0.16) : .clear)
            .overlay(alignment: .leading) { if open { Rectangle().fill(BackplaneDesign.accent).frame(width: 3) } }
            .contentShape(Rectangle())
    }
}

/// The grip on the edge between a viewer and the thread under it. Only a line follows the finger; both parts take their new size once, when it lets go:
/// a board, a model or a web page is not laid out again at every point of the drag.
struct DuoSplitHandle: View {
    /// the container, and the viewer's lower edge in it now
    let layout: DuoLayout
    let edge: CGFloat
    /// where the stacked parts begin: the rail's width
    var leading: CGFloat = 0
    @Binding var split: CGFloat?
    @State private var drag: CGFloat?

    static let hit = CGSize(width: 96, height: 44)
    /// How much of it lies over the viewer: a list's last row and a board's tools are there. The middle of the stacked thread's title bar is free.
    private static let above: CGFloat = 16

    var body: some View {
        let at = min(max((drag ?? 0) + edge, DuoLayout.paneMin), max(layout.size.height - DuoLayout.mainMin, 0))
        let middle = leading + (layout.size.width - leading) / 2
        ZStack(alignment: .topLeading) {
            if drag != nil {
                Rectangle().fill(BackplaneDesign.accent).frame(width: max(layout.size.width - leading, 0), height: 2)
                    .offset(x: leading, y: at - 1).allowsHitTesting(false)
            }
            Capsule().fill(drag == nil ? BackplaneDesign.dim : BackplaneDesign.accent).frame(width: 36, height: 5)
                .padding(3).background(BackplaneDesign.panel, in: Capsule())
                .padding(.top, Self.above - 5.5).frame(width: Self.hit.width, height: Self.hit.height, alignment: .top)
                .contentShape(Rectangle())
                .gesture(DragGesture(minimumDistance: 4, coordinateSpace: .global)
                    .onChanged { drag = $0.translation.height }
                    .onEnded { g in
                        let to = edge + g.translation.height
                        drag = nil
                        rest(DuoSplit.snapped(edge: to, crease: layout.crease.from, height: layout.size.height, paneMin: DuoLayout.paneMin, mainMin: DuoLayout.mainMin))
                    })
                .onTapGesture(count: 2) { rest(nil) }
                .offset(x: middle - Self.hit.width / 2, y: (drag == nil ? edge : at) - Self.above)
                .accessibilityElement().accessibilityLabel(Tr.k("duo.split"))
                .accessibilityValue(Tr.k(split == nil ? "duo.split.half" : (split ?? 0) < 0.5 ? "duo.split.low" : "duo.split.high"))
                .accessibilityAdjustableAction { d in rest(DuoSplit.stepped(split, larger: d == .increment)) }
                .accessibilityIdentifier("duo.split")
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private func rest(_ share: CGFloat?) {
        guard share != split else { return }
        UISelectionFeedbackGenerator().selectionChanged()
        if UIAccessibility.isReduceMotionEnabled { split = share } else { withAnimation(.snappy(duration: 0.28)) { split = share } }
    }
}
