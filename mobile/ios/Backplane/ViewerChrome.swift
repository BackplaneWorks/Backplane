import SwiftUI

// What stands around a drawing: the page on show, the board and the sheet, and the drawing's tools.
// Three directions for the first blind round, and today's look beside them. Round 1 picks one; the others and this switch go then.

enum ViewerLook: String {
    /// As before the redesign.
    case today
    /// One row: the page is a menu, the board and sheet another.
    case title
    /// One row: every page one tap away; the board and sheet float on the drawing.
    case strip
    /// No row over a board: Back floats, and a button at the lower edge opens the pages, boards and sheets.
    case dock

    /// Debug builds: BACKPLANE_VIEWER_LOOK=title|strip|dock.
    static let current: ViewerLook = {
        var look = ViewerLook.today
        #if DEBUG || BP_MEASURE
        if let asked = ProcessInfo.processInfo.environment["BACKPLANE_VIEWER_LOOK"], let known = ViewerLook(rawValue: asked) { look = known }
        #endif
        return look
    }()

    /// Pages where the dock leaves the top of the screen to the drawing.
    static let bare: Set<String> = ["Board", "Schematic", "Gerbers"]
    static let design: Set<String> = ["Board", "Schematic", "3D", "Split"]
}

/// What the viewer shows and may show, and how to go there.
struct ViewerNav {
    var pages: [DViewerRailTab]
    var tab: String
    var lit: (DViewerRailTab) -> Bool
    var openPage: (DViewerRailTab) -> Void
    var gerbers: DViewerGerbersToggle
    var split: DViewerSplitToggle
    var toggleGerbers: () -> Void
    var toggleSplit: () -> Void
    var backends: [String]
    var backend: String
    var setBackend: (String) -> Void
    var boards: [DBoardRow]
    var board: DBoardRow?
    var pickBoard: (String) -> Void
    var sheets: [DSheet]
    var sheet: DSheet?
    var parent: DSheet?
    var openSheet: (String) -> Void
    /// The full list, with its search: "boards" or "sheets".
    var browse: (String) -> Void

    /// More than these go to the list with a search.
    static let menuRows = 10

    var pageName: String {
        if let p = pages.first(where: lit), tab != "Gerbers", tab != "Split" { return Tr.t(p.label.isEmpty ? p.tab : p.label) }
        return Tr.t(tab)
    }
    var boardTitle: String { board.map { boardName($0.label).0 } ?? "" }
    /// The sheet's name on the schematic, else the board's.
    var placeName: String {
        if let sheet { return sheet.name }
        return boardTitle
    }
    var hasPlace: Bool { board != nil || sheet != nil }
    var hasChoice: Bool { boards.count > 1 || sheets.count > 1 || backends.count > 1 }
}

// MARK: the row

/// The one row over a page. `Tools` is what the page adds at its end.
struct ViewerHead<Tools: View>: View {
    let nav: ViewerNav
    let look: ViewerLook
    var back: (() -> Void)?
    var close: (() -> Void)?
    var streamer = false
    @ViewBuilder let tools: () -> Tools

    var body: some View {
        HStack(spacing: 0) {
            if let back { ViewerBack(act: back) }
            switch look {
            case .strip: ViewerPageStrip(nav: nav)
            case .dock: ViewerPlacesButton(nav: nav).frame(maxWidth: .infinity, alignment: .leading)
            default:
                ViewerPageMenu(nav: nav)
                ViewerPlaceMenu(nav: nav).frame(maxWidth: .infinity, alignment: .leading)
            }
            tools().fixedSize()
            if streamer { StreamerBadge(compact: true) }
            if let close {
                KitIconButton(symbol: "xmark", label: Tr.k("duo.viewer.close"), action: close).accessibilityIdentifier("duo.pane.close")
            }
        }
        .padding(.horizontal, Kit.Space.tight)
        .frame(minHeight: Kit.touch)
        .background(Kit.ground.ignoresSafeArea(edges: [.top, .horizontal]))
        .dChromeCap()
    }
}

struct ViewerBack: View {
    let act: () -> Void
    var body: some View {
        KitIconButton(symbol: "chevron.left", label: Tr.t("Back"), action: act).accessibilityIdentifier("data.back")
    }
}

/// A name that opens a menu.
private struct ViewerMenuLabel: View {
    let text: String
    var strong = false
    var opens = true
    var body: some View {
        HStack(spacing: Kit.Space.tight) {
            Text(verbatim: text).font(strong ? Kit.TypeRole.rowStrong : Kit.TypeRole.detail)
                .foregroundStyle(strong ? Kit.ink : Kit.secondary).lineLimit(1).truncationMode(.middle)
            if opens { Image(systemName: "chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true) }
        }
        .padding(.horizontal, Kit.Space.small)
        .frame(minWidth: Kit.touch, minHeight: Kit.touch)
        .contentShape(Rectangle())
    }
}

/// One line of a menu: what it is, a word under it, and a tick where it is on show.
private struct ViewerMenuRow: View {
    let title: String
    var sub = ""
    let symbol: String
    let on: Bool
    let act: () -> Void
    var body: some View {
        Button(action: act) {
            Text(verbatim: title)
            if !sub.isEmpty { Text(verbatim: sub) }
            Image(systemName: on ? "checkmark" : symbol)
        }
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

struct ViewerPageMenu: View {
    let nav: ViewerNav
    var body: some View {
        Menu {
            ForEach(nav.pages) { p in
                ViewerMenuRow(title: Tr.t(p.label.isEmpty ? p.tab : p.label), sub: Self.sub(p), symbol: DuoEditorIcon.symbol(p.tab), on: nav.lit(p)) { nav.openPage(p) }
                    .accessibilityIdentifier("data.vtab." + p.tab)
            }
            if nav.gerbers.visible || nav.split.visible {
                Section {
                    if nav.gerbers.visible {
                        ViewerMenuRow(title: Tr.t("Gerbers"), symbol: DuoEditorIcon.symbol("Gerbers"), on: nav.gerbers.active, act: nav.toggleGerbers)
                            .accessibilityIdentifier("data.vtab.Gerbers")
                    }
                    if nav.split.visible {
                        ViewerMenuRow(title: Tr.t("Split"), symbol: DuoEditorIcon.symbol("Split"), on: nav.split.active, act: nav.toggleSplit)
                            .accessibilityIdentifier("data.vtab.Split")
                    }
                }
            }
        } label: { ViewerMenuLabel(text: nav.pageName, strong: true) }
        .fixedSize()
        .accessibilityIdentifier("viewer.pages")
    }
    /// Why it is off, or its badge in words.
    static func sub(_ p: DViewerRailTab) -> String {
        if p.disabled { return p.why.isEmpty ? Tr.t("Disabled") : Tr.t(p.why) }
        guard let b = p.badge, !b.isDot else { return "" }
        return streamed(b.text)
    }
}

/// The board and the sheet on show; a menu where there is a choice. Long lists open with their search.
struct ViewerPlaceMenu: View {
    let nav: ViewerNav
    /// Only one list, and a long one: it opens at once.
    private var direct: String? {
        guard nav.backends.count < 2, nav.parent == nil else { return nil }
        if nav.boards.count < 2, nav.sheets.count > ViewerNav.menuRows { return "sheets" }
        if nav.sheets.count < 2, nav.boards.count > ViewerNav.menuRows { return "boards" }
        return nil
    }
    var body: some View {
        if nav.hasPlace || nav.backends.count > 1 {
            if let direct {
                Button { nav.browse(direct) } label: { label }.buttonStyle(.plain).accessibilityIdentifier("viewer.place")
            } else if nav.hasChoice {
                Menu { items } label: { label }.accessibilityIdentifier("viewer.place")
            } else {
                label
            }
        }
    }
    private var label: some View {
        ViewerMenuLabel(text: nav.hasPlace ? streamed(nav.placeName) : backendName(nav.backend), opens: nav.hasChoice)
    }
    @ViewBuilder private var items: some View {
        if let up = nav.parent {
            Button { nav.openSheet(up.id) } label: { Label(streamed(up.name), systemImage: "arrow.up") }.accessibilityIdentifier("data.viewer.sheets.up")
        }
        if nav.sheets.count > 1 {
            Section(Tr.t("Sheets")) {
                if nav.sheets.count > ViewerNav.menuRows {
                    Button { nav.browse("sheets") } label: { Label(Tr.ios_viewer_sheets_n(n: nav.sheets.count), systemImage: "magnifyingglass") }
                        .accessibilityIdentifier("data.viewer.sheets")
                } else {
                    ForEach(nav.sheets) { s in
                        ViewerMenuRow(title: streamed(s.name), symbol: "doc", on: s.id == nav.sheet?.id) { nav.openSheet(s.id) }
                            .accessibilityIdentifier("data.pick." + s.id)
                    }
                }
            }
        }
        if nav.boards.count > 1 {
            Section(Tr.t("Boards")) {
                if nav.boards.count > ViewerNav.menuRows {
                    Button { nav.browse("boards") } label: { Label(streamed(nav.boardTitle), systemImage: "magnifyingglass") }
                        .accessibilityIdentifier("data.viewer.boards")
                } else {
                    ForEach(nav.boards) { b in
                        let name = boardName(b.label)
                        ViewerMenuRow(title: streamed(name.0), sub: streamed(name.1), symbol: "cpu", on: b.value == nav.board?.value) { nav.pickBoard(b.value) }
                            .accessibilityIdentifier("data.pick." + b.value)
                    }
                }
            }
        }
        if nav.backends.count > 1 {
            Section(Tr.k("eda.backend")) {
                ForEach(nav.backends, id: \.self) { b in
                    ViewerMenuRow(title: backendName(b), symbol: "gearshape", on: b == nav.backend) { nav.setBackend(b) }
                        .accessibilityIdentifier("data.viewer.eda." + b)
                }
            }
        }
    }
}

private func backendName(_ b: String) -> String { b == "kicad" ? Tr.t("KiCad") : b }

// MARK: every page in a row

struct ViewerPageStrip: View {
    let nav: ViewerNav
    var body: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 0) {
                    ForEach(nav.pages) { p in
                        ViewerPagePill(label: Tr.t(p.label.isEmpty ? p.tab : p.label), on: nav.lit(p), off: p.disabled, badge: p.badge, value: ViewerPageMenu.sub(p)) { nav.openPage(p) }
                            .accessibilityIdentifier("data.vtab." + p.tab).id(p.tab)
                    }
                    if nav.gerbers.visible {
                        ViewerPagePill(label: Tr.t("Gerbers"), on: nav.gerbers.active, act: nav.toggleGerbers).accessibilityIdentifier("data.vtab.Gerbers").id("Gerbers")
                    }
                    if nav.split.visible {
                        ViewerPagePill(label: Tr.t("Split"), on: nav.split.active, act: nav.toggleSplit).accessibilityIdentifier("data.vtab.Split").id("Split")
                    }
                }
            }
            .onChange(of: nav.tab, initial: true) { _, t in proxy.scrollTo(t, anchor: .center) }
            .clipped()
        }
        .frame(maxWidth: .infinity)
    }
}

private struct ViewerPagePill: View {
    let label: String
    let on: Bool
    var off = false
    var badge: DViewerRailBadge?
    var value = ""
    let act: () -> Void
    var body: some View {
        Button(action: act) {
            HStack(spacing: Kit.Space.tight) {
                Text(verbatim: label).font(Kit.TypeRole.detail.weight(on ? .semibold : .regular)).foregroundStyle(on ? Kit.ink : off ? Kit.tertiary : Kit.secondary)
                if let badge { DViewerRailBadgeView(badge: badge) }
            }
            .padding(.horizontal, Kit.Space.medium).frame(minHeight: 34)
            .background(on ? Kit.card : .clear, in: Capsule())
            .frame(minWidth: Kit.touch, minHeight: Kit.touch)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityValue(value)
    }
}

// MARK: pages, boards and sheets from the lower edge

struct ViewerPlacesButton: View {
    let nav: ViewerNav
    @State private var open = false
    var body: some View {
        Button { open = true } label: {
            HStack(spacing: Kit.Space.small) {
                Image(systemName: DuoEditorIcon.symbol(nav.tab)).foregroundStyle(Kit.accent)
                Text(verbatim: nav.pageName).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).lineLimit(1).fixedSize()
                if nav.hasPlace { Text(verbatim: streamed(nav.placeName)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(1).truncationMode(.middle) }
                Image(systemName: "chevron.up").font(.caption2.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true)
            }
            .padding(.horizontal, Kit.Space.medium).frame(minHeight: Kit.touch).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("viewer.places")
        .sheet(isPresented: $open) { ViewerPlaces(nav: nav) { open = false } }
    }
}

struct ViewerPlaces: View {
    let nav: ViewerNav
    let done: () -> Void
    @State private var query = ""
    private func hit(_ words: String...) -> Bool {
        let asked = query.split(whereSeparator: \.isWhitespace)
        return asked.allSatisfy { w in words.contains { $0.localizedCaseInsensitiveContains(w) } }
    }
    var body: some View {
        NavigationStack {
            Group {
                if nav.sheets.count + nav.boards.count > ViewerNav.menuRows {
                    list.searchable(text: $query, prompt: Tr.t("Search"))
                } else { list }
            }
            .navigationTitle(Tr.t("Viewer")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(Tr.t("Done"), action: done) } }
        }
        .presentationDetents([.medium, .large])
    }
    private var list: some View {
        List {
            if query.isEmpty {
                Section { pages }.listRowBackground(Color.clear).listRowInsets(EdgeInsets())
            }
            if nav.sheets.count > 1 {
                Section(Tr.t("Sheets")) {
                    ForEach(nav.sheets.filter { hit($0.name, $0.file) }) { s in
                        row(s.name, (s.file as NSString).lastPathComponent, on: s.id == nav.sheet?.id) { nav.openSheet(s.id) }
                            .padding(.leading, query.isEmpty ? CGFloat(min(s.depth, 6)) * Kit.Space.medium : 0)
                            .accessibilityIdentifier("data.pick." + s.id)
                    }
                }
            }
            if nav.boards.count > 1 {
                Section(Tr.t("Boards")) {
                    ForEach(nav.boards.filter { hit($0.label) }) { b in
                        let name = boardName(b.label)
                        row(name.0, name.1, on: b.value == nav.board?.value) { nav.pickBoard(b.value) }
                            .accessibilityIdentifier("data.pick." + b.value)
                    }
                }
            }
            if nav.backends.count > 1, query.isEmpty {
                Section(Tr.k("eda.backend")) {
                    ForEach(nav.backends, id: \.self) { b in
                        row(backendName(b), "", on: b == nav.backend) { nav.setBackend(b) }.accessibilityIdentifier("data.viewer.eda." + b)
                    }
                }
            }
        }
        .kitList()
    }
    private var pages: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 84), spacing: Kit.Space.small)], spacing: Kit.Space.small) {
            ForEach(nav.pages) { p in
                tile(Tr.t(p.label.isEmpty ? p.tab : p.label), p.tab, on: nav.lit(p), off: p.disabled, badge: p.badge, value: ViewerPageMenu.sub(p)) { nav.openPage(p) }
            }
            if nav.gerbers.visible { tile(Tr.t("Gerbers"), "Gerbers", on: nav.gerbers.active, act: nav.toggleGerbers) }
            if nav.split.visible { tile(Tr.t("Split"), "Split", on: nav.split.active, act: nav.toggleSplit) }
        }
    }
    private func tile(_ label: String, _ tab: String, on: Bool, off: Bool = false, badge: DViewerRailBadge? = nil, value: String = "", act: @escaping () -> Void) -> some View {
        Button { act(); done() } label: {
            VStack(spacing: Kit.Space.tight) {
                Image(systemName: DuoEditorIcon.symbol(tab)).font(.title3)
                    .overlay(alignment: .topTrailing) { if let badge { DViewerRailBadgeView(badge: badge).fixedSize().offset(x: 18, y: -6) } }
                Text(verbatim: label).font(Kit.TypeRole.meta).multilineTextAlignment(.center)
            }
            .foregroundStyle(on ? Kit.onAccent : off ? Kit.tertiary : Kit.ink)
            .frame(maxWidth: .infinity, minHeight: 68)
            .background(on ? Kit.accentFill : Kit.card, in: RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityValue(value)
        .accessibilityIdentifier("data.vtab." + tab)
    }
    private func row(_ title: String, _ sub: String, on: Bool, act: @escaping () -> Void) -> some View {
        Button { act(); done() } label: {
            KitRow(title: streamed(title), strong: on, leading: {
                Image(systemName: "checkmark").foregroundStyle(Kit.accent).opacity(on ? 1 : 0).accessibilityHidden(true)
            }, detail: { if !sub.isEmpty { Text(verbatim: streamed(sub)) } })
        }
        .buttonStyle(KitRowPress())
        .accessibilityAddTraits(on ? .isSelected : [])
        .kitListRow()
    }
}

// MARK: on the drawing

/// The drawing's own tools, by the thumb at its trailing edge. On a low screen they lie in a row.
struct ViewerToolRail: View {
    let actions: [ViewerAction]
    @Environment(\.verticalSizeClass) private var vertical
    var body: some View {
        let layout = vertical == .compact ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
        layout {
            ForEach(actions) { a in
                KitIconButton(symbol: a.icon, label: a.title, tint: a.on ? Kit.accent : Kit.ink, action: a.act)
                    .accessibilityAddTraits(a.on ? .isSelected : []).accessibilityIdentifier(a.id)
            }
        }
        .kitFloating(in: RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
        .padding(Kit.Space.small)
        .dChromeCap()
    }
}

/// The ground of something over a model: a bar of buttons, or a list opened from one.
struct ViewerFloat: ViewModifier {
    var list = false
    func body(content: Content) -> some View {
        if ViewerLook.current == .today {
            content.background(BackplaneDesign.panel.opacity(list ? 0.96 : 0.92), in: RoundedRectangle(cornerRadius: DRadius.card))
                .overlay(RoundedRectangle(cornerRadius: DRadius.card).stroke(BackplaneDesign.line, lineWidth: 1))
        } else if list {
            content.background(Kit.card, in: RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous)).shadow(color: .black.opacity(0.18), radius: 16, y: 6)
        } else {
            content.kitFloating(in: RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
        }
    }
}
