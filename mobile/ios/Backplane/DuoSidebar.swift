import SwiftUI

// The persistent sidebar's own controls, beside the open page on a wide canvas (iPhone Duo unfolded, iPad). Every main action is a full-width row
// with its icon and its word: nothing sits in a "…" menu. The narrow screen keeps its row of tiles (DataThreadsView.actionBar).

enum DuoSidebarMetrics {
    static let rowHeight: CGFloat = 48
    static let inset: CGFloat = 10
}

/// One row of the sidebar: icon, word, a count or status at its end. `selected`: its page is the one open beside the sidebar.
struct DuoSidebarRow<Icon: View>: View {
    let title: String
    var detail = ""
    var detailColor = BackplaneDesign.dim
    var badge = 0
    var primary = false
    var selected = false
    @ViewBuilder var icon: () -> Icon

    private var ink: Color { primary ? BackplaneDesign.onAccent : BackplaneDesign.text }
    var body: some View {
        HStack(spacing: 12) {
            icon().frame(width: 30, height: 32)
            Text(title).dui(16, weight: primary || selected ? .semibold : .medium).foregroundStyle(ink)
                .lineLimit(2).multilineTextAlignment(.leading)
            Spacer(minLength: 4)
            if !detail.isEmpty { Text(detail).dui(12).foregroundStyle(detailColor).lineLimit(1) }
            if badge > 0 {
                Text(verbatim: "\(badge)").dmono(12, bold: true).foregroundStyle(BackplaneDesign.bad)
                    .padding(.horizontal, 7).padding(.vertical, 2)
                    .background(BackplaneDesign.bad.opacity(0.14), in: Capsule()).dChromeCap()
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: DuoSidebarMetrics.rowHeight, alignment: .leading)
        .background(primary ? BackplaneDesign.accent : selected ? BackplaneDesign.accent.opacity(0.16) : .clear,
                    in: RoundedRectangle(cornerRadius: DRadius.control))
        .contentShape(RoundedRectangle(cornerRadius: DRadius.control))
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

extension DuoSidebarRow where Icon == DuoSidebarSymbol {
    init(_ title: String, symbol: String, badge: Int = 0, primary: Bool = false, selected: Bool = false) {
        self.init(title: title, badge: badge, primary: primary, selected: selected) { DuoSidebarSymbol(name: symbol, primary: primary, selected: selected) }
    }
}

struct DuoSidebarSymbol: View {
    let name: String
    var primary = false
    var selected = false
    var body: some View {
        Image(systemName: name).font(.system(size: 18, weight: .medium))
            .foregroundStyle(primary ? BackplaneDesign.onAccent : selected ? BackplaneDesign.accent : BackplaneDesign.dim)
    }
}

/// Bub, New, Search and Focus at the sidebar's head. `newMenu` is the same menu the tiles' New opens.
struct DuoSidebarActions<NewMenu: View>: View {
    let client: DataClient
    var bub: DBot?
    var bubAsks = false
    var bubStatus = ""
    var bubStatusColor = BackplaneDesign.dim
    var focusTitle: String
    var focusBadge = 0
    /// the open page: a thread's id, or a page's name with "@" before it (`@settings`)
    var selected = ""
    let openBub: () -> Void
    let search: () -> Void
    /// to the Focus section of the list below; nil on a hub with no sections
    let openFocus: (() -> Void)?
    @ViewBuilder var newMenu: () -> NewMenu
    @Environment(\.duoDense) private var duoDense
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View { if duoDense && !typeSize.isAccessibilitySize { tools } else { rows } }

    /// On a short screen the four are icons in one row, as the desktop's sidebar has them: the height is the list's.
    private var tools: some View {
        HStack(spacing: 0) {
            Menu { newMenu() } label: {
                Image(systemName: "plus").font(.system(size: 17, weight: .semibold)).foregroundStyle(BackplaneDesign.onAccent)
                    .frame(width: 36, height: 32).background(BackplaneDesign.accent, in: RoundedRectangle(cornerRadius: DRadius.control))
                    .frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
            }.accessibilityLabel(Tr.t("New")).accessibilityIdentifier("data.new")
            if let b = bub {
                Button(action: openBub) {
                    tool(open: selected == b.thread) {
                        if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: 26, bouncing: bubAsks) }
                        else { Text(verbatim: "@").dmono(17, bold: true).foregroundStyle(BackplaneDesign.accent) }
                    }
                }.accessibilityLabel(streamed(b.name)).accessibilityValue(bubStatus).accessibilityAddTraits(selected == b.thread ? .isSelected : []).accessibilityIdentifier("data.home.bub")
            }
            Button(action: search) { tool { DuoSidebarSymbol(name: "magnifyingglass") } }
                .disabled(!client.has("search")).opacity(client.has("search") ? 1 : 0.5)
                .accessibilityLabel(Tr.t("Search")).accessibilityIdentifier("data.home.search")
            if let openFocus {
                Button(action: openFocus) {
                    tool { DuoSidebarSymbol(name: "scope") }.overlay(alignment: .topTrailing) {
                        if focusBadge > 0 {
                            Text(verbatim: focusBadge > 9 ? "9+" : "\(focusBadge)").font(.system(size: 10, weight: .bold, design: .monospaced)).foregroundStyle(BackplaneDesign.onAccent)
                                .padding(.horizontal, 4).frame(minWidth: 16, minHeight: 16).background(BackplaneDesign.bad, in: Capsule()).padding(2)
                        }
                    }
                }.accessibilityLabel(focusTitle).accessibilityValue(focusBadge > 0 ? "\(focusBadge)" : "").accessibilityIdentifier("duo.sidebar.focus")
            }
        }
        .buttonStyle(.plain).padding(.horizontal, 6).padding(.bottom, 2).background(BackplaneDesign.panel)
    }
    private func tool<Icon: View>(open: Bool = false, @ViewBuilder _ icon: () -> Icon) -> some View {
        icon().frame(width: 36, height: 32).background(open ? BackplaneDesign.accent.opacity(0.16) : .clear, in: RoundedRectangle(cornerRadius: DRadius.control))
            .frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
    }

    private var rows: some View {
        VStack(spacing: 2) {
            Menu { newMenu() } label: { DuoSidebarRow(Tr.t("New"), symbol: "plus", primary: true) }
                .accessibilityLabel(Tr.t("New")).accessibilityIdentifier("data.new").padding(.bottom, 4)
            if let b = bub {
                Button(action: openBub) {
                    DuoSidebarRow(title: b.name, detail: bubStatus, detailColor: bubStatusColor, selected: selected == b.thread) {
                        if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: 28, bouncing: bubAsks) }
                        else { Text(verbatim: "@").dmono(17, bold: true).foregroundStyle(BackplaneDesign.accent) }
                    }
                }.accessibilityIdentifier("data.home.bub")
            }
            Button(action: search) { DuoSidebarRow(Tr.t("Search"), symbol: "magnifyingglass") }
                .disabled(!client.has("search")).opacity(client.has("search") ? 1 : 0.5).accessibilityIdentifier("data.home.search")
            if let openFocus {
                Button(action: openFocus) { DuoSidebarRow(focusTitle, symbol: "scope", badge: focusBadge) }.accessibilityIdentifier("duo.sidebar.focus")
            }
        }
        .buttonStyle(.plain)
        .padding(.horizontal, DuoSidebarMetrics.inset).padding(.vertical, 8)
    }
}

/// Settings, always at the sidebar's foot, under the list.
struct DuoSidebarFoot: View {
    var selected = ""
    let openSettings: () -> Void
    @Environment(\.duoDense) private var dense
    var body: some View {
        VStack(spacing: 0) {
            DLine()
            Button(action: openSettings) { DuoSidebarRow(Tr.t("Settings"), symbol: "gearshape", selected: selected == "@settings") }
                .buttonStyle(.plain).accessibilityIdentifier("data.settings")
                .padding(.horizontal, dense ? 4 : DuoSidebarMetrics.inset).padding(.vertical, dense ? 0 : 4)
        }.background(BackplaneDesign.panel)
    }
}

/// A list row whose page may be the open one: its ground tinted, an accent bar at its leading edge, and selected for VoiceOver.
struct DuoOpenRow: ViewModifier {
    let open: Bool
    let fill: Color
    @Environment(\.rowGround) private var ground
    func body(content: Content) -> some View {
        content.listRowInsets(EdgeInsets()).listRowSeparator(.hidden)
            .listRowBackground((ground ?? fill).overlay(open ? BackplaneDesign.accent.opacity(0.16) : .clear)
                .overlay(alignment: .leading) { if open { Rectangle().fill(BackplaneDesign.accent).frame(width: 3) } })
            .accessibilityAddTraits(open ? .isSelected : [])
    }
}
