import SwiftUI

// The workspace on a screen that folds. Folded it is the phone's one column. Unfolded the same column stands beside a sidebar that stays, and a press
// puts the viewer beside or above the open thread. An active division keeps them on separate halves.
// The column in the middle is one NavigationStack in one place of the tree in every shape. Folding and unfolding only gives it another size, so the
// open thread keeps its scroll position, its draft and its keyboard. That is why this is not a NavigationSplitView, which moves pages between columns.

@MainActor @Observable final class DuoDeck {
    fileprivate(set) var layout = DuoLayout()
    /// Two or more parts fit. Kept apart from `layout`: a page that only asks this is not drawn again at every new size.
    fileprivate(set) var wide = false
    /// `layout.landscape`, kept apart as `wide` is.
    fileprivate(set) var landscape = false
    var showsBack: Bool { layout.showsBack(depth: depth) }
    /// The redesigned home stands as a page of its own on the wide side, so its first page has a Back.
    private static let homeOverview = ["inbox", "bench"].contains(DataThreadsView.design)
    /// The open page: a thread's or a room's id, or a page's name with "@" before it (`@focus`, `@settings`); "" on the welcome page.
    private(set) var selected = ""
    /// How many pages are open on the column's stack.
    var depth = 0 { didSet { if depth == 0 { selected = "" } } }
    private(set) var pane: DViewerRoute?
    var sideAsk: String?
    /// Search results replace the inbox without closing the sidebar or changing its selected tab.
    var sidebarListsRuns = false
    /// The sidebar shows the home with its own New and Bub, not search results. True at first, so the open half does not flash its own.
    var sidebarShowsInbox = true
    private var sidebar: Bool
    /// The sidebar slid over two open parts. It is never kept: a choice in it, or a press beside it, puts it away.
    private var drawer = false
    @ObservationIgnored private var sessions: [String: DesignSession] = [:]
    #if DEBUG
    /// BACKPLANE_DUO, for a check without hands: pane, drawer (the sidebar over both parts, with pane), sidebar or nosidebar, tabletop
    @ObservationIgnored private let asked = Set((ProcessInfo.processInfo.environment["BACKPLANE_DUO"] ?? "").split(separator: ",").map(String.init))
    #endif

    init() {
        sidebar = UserDefaults.standard.object(forKey: "duo.sidebar") as? Bool ?? true
        #if DEBUG
        if asked.contains("sidebar") { sidebar = true } else if asked.contains("nosidebar") { sidebar = false }
        #endif
    }

    /// The viewer stands beside its own thread, not beside a room, Settings or the welcome page (it comes back with the thread).
    var paneShown: Bool { wide && depth > 0 && pane != nil && pane?.id == selected }
    var drawerShown: Bool { drawer && layout.overlays(pane: paneShown) }
    var sidebarShown: Bool { wide && (layout.overlays(pane: paneShown) ? drawer : sidebar) }

    /// What the system keeps free over a page whose bar stands at the side, and takes the presses of (BarGround measures it): nothing to press goes up there.
    var sideTop: CGFloat = 0
    /// A chat beside its viewer has no bar at the side: its head begins where the viewer's does.
    var headTop: CGFloat { paneShown && landscape && !layout.stacked ? sideTop : 0 }

    var railShown: Bool { layout.railShown(sidebar: sidebarShown, pane: paneShown) }
    func openSidebar(_ ask: String?) {
        sideAsk = ask
        if !sidebarShown { toggleSidebar() }
    }

    private func animate(_ change: () -> Void) {
        if UIAccessibility.isReduceMotionEnabled { change() } else { withAnimation(.snappy(duration: 0.28), change) }
    }
    func toggleSidebar() {
        animate { if layout.overlays(pane: paneShown) { drawer.toggle() } else { sidebar.toggle() } }
        if !layout.overlays(pane: paneShown) { UserDefaults.standard.set(sidebar, forKey: "duo.sidebar") }
    }
    func closeDrawer() { if drawer { animate { drawer = false } } }
    func show(_ route: DViewerRoute) { animate { drawer = false; pane = route } }
    func closePane() { animate { drawer = false; pane = nil } }
    /// The thread's viewer button: its viewer beside it, or away again.
    func togglePane(_ thread: String) { if paneShown { closePane() } else { show(DViewerRoute(id: thread)) } }
    func isOpen(_ thread: String) -> Bool { paneShown && pane?.id == thread }

    /// A page came up. The open viewer goes along to the thread now on show.
    func appeared(_ page: String, thread: Bool) {
        selected = page
        if thread, let p = pane, p.id != page { pane = DViewerRoute(id: page) }
        #if DEBUG
        if thread, asked.contains("pane"), pane == nil { pane = DViewerRoute(id: page); drawer = asked.contains("drawer") }
        #endif
    }
    /// What the thread's viewer had open (tab, board, sheet, notes), the same whether it is beside the thread or over it.
    func session(_ thread: String) -> DesignSession {
        if let s = sessions[thread] { return s }
        let s = DesignSession(); sessions[thread] = s
        return s
    }
    func resetSession(_ thread: String) { sessions[thread] = nil }

    /// The container as it is now. The view compares this whole value, so a hinge that moves without a new size is heard too.
    fileprivate func read(_ geo: GeometryProxy, accessibilityText: Bool) -> DuoLayout {
        let i = geo.safeAreaInsets
        var l = DuoLayout(size: geo.size, leading: i.leading, trailing: i.trailing, top: i.top, bottom: i.bottom)
        // the fold as the system gives it; its strip is active while the phone is half folded
        #if compiler(>=6.4)
        if #available(iOS 27.1, *), let r = geo.reservedRegions(kind: .division, options: [.includeInactive]).first {
            l.halfFolded = r.isActive
            let m = r.margins, f = r.frame
            l.division = r.isActive ? CGRect(x: f.minX - m.leading, y: f.minY - m.top, width: f.width + m.leading + m.trailing, height: f.height + m.top + m.bottom) : f
        }
        #endif
        l.homeOverview = Self.homeOverview
        l.accessibilityText = accessibilityText
        #if DEBUG
        if asked.contains("tabletop"), l.division == nil {
            let mid = l.crease.from
            l.division = l.fold == .vertical ? CGRect(x: mid - 10, y: 0, width: 20, height: geo.size.height) : CGRect(x: 0, y: mid - 10, width: geo.size.width, height: 20)
            l.halfFolded = true
        }
        #endif
        return l
    }
    fileprivate func measured(_ l: DuoLayout) {
        guard l != layout else { return }
        if !l.overlays(pane: paneShown) { drawer = false }
        layout = l
        if landscape != l.landscape { landscape = l.landscape }
        if wide != l.wide { wide = l.wide; if !wide { drawer = false } }
    }
}

struct DuoWorkspace<Side: View, Main: View, Rail: View>: View {
    let client: DataClient
    let deck: DuoDeck
    @ViewBuilder let side: () -> Side
    @ViewBuilder let main: () -> Main
    @ViewBuilder let rail: () -> Rail
    @State private var split: CGFloat?
    @Environment(\.dynamicTypeSize) private var typeSize

    private var geometry: DuoLayout {
        var result = deck.layout
        result.split = split
        return result
    }

    var body: some View {
        let layout = geometry
        let dense = DuoDensity.dense(screenHeight: layout.size.height + layout.top + layout.bottom)
        let stacked = layout.stacked
        VStack(spacing: 0) {
            DuoPlaces(layout: layout, sidebar: deck.sidebarShown, pane: deck.paneShown) {
                main().environment(\.duoDense, dense || (stacked && deck.paneShown)).layoutValue(key: DuoPartKey.self, value: .main)
                    .accessibilityHidden(deck.drawerShown)
                if deck.paneShown, let route = deck.pane {
                    DuoPane(client: client, deck: deck, route: route)
                        .overlay(alignment: !stacked ? .leading : .bottom) { edge(vertical: !stacked) }
                        .layoutValue(key: DuoPartKey.self, value: .pane)
                        .transition(!stacked ? .move(edge: .trailing) : .move(edge: .top))
                        .accessibilityHidden(deck.drawerShown)
                }
                if deck.railShown {
                    rail()
                        .layoutValue(key: DuoPartKey.self, value: .rail)
                        .accessibilityHidden(deck.drawerShown)
                }
                if deck.drawerShown {
                    Color.black.opacity(0.35).ignoresSafeArea().contentShape(Rectangle()).onTapGesture { deck.closeDrawer() }
                        .accessibilityHidden(true).transition(.opacity)
                }
                if deck.sidebarShown {
                    side()
                        .overlay(alignment: .trailing) { edge(vertical: true) }
                        .layoutValue(key: DuoPartKey.self, value: .sidebar)
                        .transition(.move(edge: .leading))
                }
            }
            .environment(\.duoDense, dense)
            .overlay(alignment: .topLeading) {
                if stacked && !layout.halfFolded && deck.paneShown && !deck.drawerShown {
                    GeometryReader { proxy in
                        let frames = layout.frames(shown: proxy.size, sidebar: deck.sidebarShown, pane: true)
                        if let edge = frames[.pane]?.maxY, edge > 0, proxy.size.height >= layout.size.height - 1 {
                            DuoSplitHandle(layout: layout, edge: edge, leading: DuoLayout.railWidth, split: $split)
                        }
                    }
                }
            }
            // a row of its own: a page's own stack does not hear of an inset set outside it, and its composer would lie under the strip
            if !client.streamer { DDownloadStrip() }
        }
        .background(BackplaneDesign.panel.ignoresSafeArea())
        // the size without the keyboard and with the strip's row: neither typing nor a download may turn two columns into one
        .background {
            GeometryReader { geo in
                Color.clear
                    .onChange(of: deck.read(geo, accessibilityText: typeSize.isAccessibilitySize), initial: true) { _, l in deck.measured(l) }
            }.ignoresSafeArea(.keyboard)
        }
        .environment(deck)
    }
    private func edge(vertical: Bool) -> some View {
        Rectangle().fill(BackplaneDesign.line).frame(width: vertical ? 1 : nil, height: vertical ? nil : 1).ignoresSafeArea().allowsHitTesting(false)
    }
}

private struct DuoPartKey: LayoutValueKey { static let defaultValue: DuoPart? = nil }

private struct DuoPlaces: Layout {
    let layout: DuoLayout
    let sidebar: Bool, pane: Bool
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize { proposal.replacingUnspecifiedDimensions() }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let frames = layout.frames(shown: bounds.size, sidebar: sidebar, pane: pane)
        for v in subviews {
            // a part on its way out (its slide is still on) keeps the place it would have
            let part = v[DuoPartKey.self]
            let f = part.flatMap { frames[$0] ?? layout.frames(shown: bounds.size, sidebar: true, pane: true)[$0] } ?? CGRect(origin: .zero, size: bounds.size)
            v.place(at: CGPoint(x: bounds.minX + f.minX, y: bounds.minY + f.minY), anchor: .topLeading, proposal: ProposedViewSize(f.size))
        }
    }
}

/// The viewer beside the thread: the same viewer a phone opens over it, with a close button for the back arrow.
private struct DuoPane: View {
    let client: DataClient
    let deck: DuoDeck
    let route: DViewerRoute
    var body: some View {
        NavigationStack {
            DViewerPage(client: client, route: route, session: deck.session(route.id)).id(route)
                .environment(\.duoClose) { deck.closePane() }
        }
        .clipShape(DuoPaneEdge(stacked: deck.layout.stacked))
        .accessibilityElement(children: .contain).accessibilityIdentifier("duo.pane")
    }
}

/// The pane is cut off where another part begins, and nowhere else: the system stands the pane's own bar past its frame, in the column with the clock, and a
/// plain `clipped()` cut that off, its Close with it.
private struct DuoPaneEdge: Shape {
    /// The thread is under the pane, not at its left.
    let stacked: Bool
    func path(in r: CGRect) -> Path {
        let far: CGFloat = 400
        return Path(CGRect(x: r.minX, y: r.minY - far, width: r.width + far, height: r.height + (stacked ? far : 2 * far)))
    }
}

/// The screen of a viewer link: a thread's viewer, a project's own, or one file.
struct DViewerPage: View {
    let client: DataClient
    let route: DViewerRoute
    var session: DesignSession?
    var body: some View {
        if let t = client.threads.first(where: { $0.id == route.id }) { DataViewerView(client: client, thread: t, openFile: route.file, line: route.line, tab: route.tab, session: session) }
        // a project's own viewer (the project page's Board / Schematic / 3D / Files): no thread, the project's folder (`project-home-<id>`)
        else if route.id.hasPrefix("project-home-") && route.id.count > "project-home-".count {
            let pid = String(route.id.dropFirst("project-home-".count))
            DataViewerView(client: client, thread: DThread.stub(id: route.id, project: pid, title: client.projects.first { $0.id == pid }?.title ?? route.id), openFile: route.file, line: route.line, tab: route.tab)
        }
        else if !route.file.isEmpty { DataViewerView(client: client, thread: DThread.stub(id: route.id, title: (route.file as NSString).lastPathComponent), openFile: route.file, line: route.line) }
        else { DLoading(text: Tr.t(client.conn == .online ? "Loading the thread…" : "Connecting to the hub…")) } // never a blank page while the thread list comes
    }
}

private struct DuoCloseKey: EnvironmentKey { static let defaultValue: (() -> Void)? = nil }
extension EnvironmentValues {
    /// Set inside the viewer's pane: its title bar closes the pane, there is nothing to go back to.
    var duoClose: (() -> Void)? { get { self[DuoCloseKey.self] } set { self[DuoCloseKey.self] = newValue } }
}

extension View {
    /// Tells the workspace which page is open, for the sidebar's highlight and for the viewer beside a thread.
    func duoPage(_ id: String, thread: Bool = false) -> some View { modifier(DuoPageMark(id: id, thread: thread)) }
}
private struct DuoPageMark: ViewModifier {
    let id: String, thread: Bool
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    func body(content: Content) -> some View { content.onAppear { deck?.appeared(id, thread: thread) } }
}

/// A title bar's first buttons: back; the sidebar's button while the sidebar is away (it has its own in its head); or the pane's close. An overview stays
/// reachable behind the first page opened from the sidebar.
struct DuoLeading: View {
    let back: () -> Void
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    @Environment(\.duoClose) private var close
    var body: some View {
        if let close {
            button("xmark", Tr.k("duo.viewer.close"), "duo.pane.close", close)
        } else {
            HStack(spacing: 4) {
                if deck?.wide == true, deck?.sidebarShown == false, deck?.railShown != true { DuoSidebarToggle() }
                if deck?.showsBack != false { button("chevron.left", Tr.t("Back"), "data.back", back) }
            }
        }
    }
    private func button(_ icon: String, _ label: String, _ id: String, _ act: @escaping () -> Void) -> some View {
        Button(action: act) {
            // no width of its own: the bar pads a button to a full press, and more here comes off the title
            Image(systemName: icon).font(.system(size: 16, weight: .semibold)).foregroundStyle(BackplaneDesign.text)
                .frame(minHeight: 44).contentShape(Rectangle())
        }.accessibilityLabel(label).accessibilityIdentifier(id)
    }
}

struct DuoSidebarToggle: View {
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    var body: some View {
        if let deck {
            Button { deck.toggleSidebar() } label: {
                Image(systemName: "sidebar.leading").font(.system(size: 17, weight: .medium)).foregroundStyle(BackplaneDesign.text)
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityLabel(Tr.k(deck.sidebarShown ? "duo.sidebar.hide" : "duo.sidebar.show")).accessibilityIdentifier("duo.sidebar.toggle")
            .keyboardShortcut("s", modifiers: [.command, .control])
        }
    }
}

/// Beside the sidebar before anything is open.
struct DuoWelcome: View {
    let client: DataClient
    let bub: DBot?
    let openBub: () -> Void
    let newThread: () -> Void
    var body: some View {
        VStack(spacing: 18) {
            BrandMark(size: 44)
            Text(Tr.t("Pick a thread or start one")).dui(17, weight: .medium).foregroundStyle(BackplaneDesign.dim).multilineTextAlignment(.center)
            VStack(spacing: 10) {
                Button(Tr.t("New thread"), action: newThread).buttonStyle(DButton(primary: true)).accessibilityIdentifier("duo.welcome.new")
                if bub != nil { Button(Tr.t("Talk to Bub"), action: openBub).buttonStyle(DButton()).accessibilityIdentifier("duo.welcome.bub") }
            }
        }
        .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(BackplaneDesign.background)
    }
}
