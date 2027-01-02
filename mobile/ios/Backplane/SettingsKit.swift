import SwiftUI

// The pieces every settings page is made of: a group of rows on the ground, a row with its control, a choice, a link to another page.
// Built on the shared kit (DesignKit.swift). Headings are plain sentence case, groups have no outline, and a whole row is pressed, not its switch.

enum SettingsMetric {
    static let side = Kit.Space.gutter
    /// Settings read badly as one line across an unfolded Duo or an iPad: the column stops here and stands in the middle.
    static let column: CGFloat = 680
    static let tile: CGFloat = 30
}

/// A group of rows: its name over it, what it means under it.
struct DSettingsCard<Content: View>: View {
    let title: String?
    var danger = false
    var footer: String? = nil
    @ViewBuilder let content: () -> Content
    @Environment(\.colorSchemeContrast) private var contrast

    init(_ title: String? = nil, danger: Bool = false, footer: String? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.danger = danger
        self.footer = footer
        self.content = content
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous)
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if let title, !title.isEmpty {
                Text(title).font(Kit.TypeRole.detail.weight(.semibold)).foregroundStyle(Kit.secondary)
                    .padding(.horizontal, SettingsMetric.side).accessibilityAddTraits(.isHeader)
            }
            VStack(alignment: .leading, spacing: 0) { content() }
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Kit.card, in: shape)
                .clipShape(shape)
                .overlay { if contrast == .increased { shape.strokeBorder(Kit.hairline, lineWidth: 1) } }
            if let footer, !footer.isEmpty {
                Text(footer).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary)
                    .fixedSize(horizontal: false, vertical: true).padding(.horizontal, SettingsMetric.side)
            }
        }
    }
}

/// Between two rows of a group, from where their text begins.
struct SettingsLine: View {
    var inset = SettingsMetric.side
    var body: some View { Rectangle().fill(Kit.hairline).frame(height: 0.5).padding(.leading, inset).accessibilityHidden(true) }
}

/// A row's name and what it does.
struct SettingsLabel: View {
    let title: String
    var subtitle: String? = nil
    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.hair) {
            Text(title).font(Kit.TypeRole.row).foregroundStyle(Kit.ink)
            if let subtitle, !subtitle.isEmpty { Text(subtitle).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
        }
        .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
    }
}

private struct SettingsRowFrame: ViewModifier {
    let highlighted: Bool
    func body(content: Content) -> some View {
        content.padding(.horizontal, SettingsMetric.side).padding(.vertical, Kit.Space.medium)
            .frame(maxWidth: .infinity, minHeight: 52, alignment: .leading)
            .background(highlighted ? Kit.accent.opacity(0.16) : .clear)
    }
}
extension View {
    /// The space round a settings row, and the colour that shows which one a search found.
    func settingsRow(highlighted: Bool = false) -> some View { modifier(SettingsRowFrame(highlighted: highlighted)) }
}

/// Name on the left, control on the right; at the accessibility text sizes the control goes under the name.
struct DSettingsRow<Control: View>: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    let title: String
    var subtitle: String? = nil
    var highlighted = false
    @ViewBuilder let control: () -> Control

    var body: some View {
        let stack = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: Kit.Space.small)) : AnyLayout(HStackLayout(spacing: Kit.Space.medium))
        stack {
            SettingsLabel(title: title, subtitle: subtitle).frame(maxWidth: .infinity, alignment: .leading)
            control()
        }
        .settingsRow(highlighted: highlighted)
    }
}

/// A name over a wider control, or a block of its own.
struct DSettingsBlockRow<Content: View>: View {
    let title: String?
    var subtitle: String? = nil
    var highlighted = false
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let title, !title.isEmpty { SettingsLabel(title: title, subtitle: subtitle) }
            content()
        }
        .settingsRow(highlighted: highlighted)
    }
}

/// A switch: the whole row is the press, and VoiceOver reads the name with it.
struct SettingsToggle: View {
    let title: String
    var subtitle: String? = nil
    var highlighted = false
    let id: String
    @Binding var on: Bool
    var body: some View {
        Toggle(isOn: $on) { SettingsLabel(title: title, subtitle: subtitle) }
            .tint(Kit.accentFill)
            .accessibilityIdentifier(id)
            .settingsRow(highlighted: highlighted)
    }
}

/// One of a few, all in sight and one press away. Where the words do not fit side by side (a large text size, a long language) they stand
/// under each other with a check at the chosen one.
struct SettingsChoice<V: Hashable>: View {
    let options: [(label: String, value: V)]
    @Binding var value: V
    var disabled = false
    var optionId: ((V) -> String)? = nil
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.accessibilityReduceMotion) private var still
    @Namespace private var space

    var body: some View {
        Group {
            if size.isAccessibilitySize { list } else { ViewThatFits(in: .horizontal) { strip; list } }
        }
        .kitHaptic(.pick, trigger: value)
        .disabled(disabled)
        .accessibilityElement(children: .contain)   // an identifier on the whole leaves the choices their own
    }

    private func pick(_ v: V) { if still { value = v } else { withAnimation(Kit.Motion.quick) { value = v } } }

    private var strip: some View {
        HStack(spacing: 0) {
            ForEach(options, id: \.value) { o in
                let on = o.value == value
                Button { pick(o.value) } label: {
                    Text(o.label).font(Kit.TypeRole.detail.weight(on ? .semibold : .medium))
                        .foregroundStyle(on ? Kit.ink : Kit.secondary).lineLimit(1).fixedSize()
                        .padding(.horizontal, Kit.Space.small).frame(maxWidth: .infinity, minHeight: Kit.touch)
                        .background { if on { Capsule().fill(Kit.raised).padding(3).matchedGeometryEffect(id: "on", in: space) } }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
                .accessibilityIdentifier(optionId?(o.value) ?? "")
            }
        }
        .background(Kit.well, in: Capsule())
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(options, id: \.value) { o in
                let on = o.value == value
                Button { pick(o.value) } label: {
                    HStack(spacing: Kit.Space.medium) {
                        Text(o.label).font(Kit.TypeRole.row).foregroundStyle(Kit.ink).multilineTextAlignment(.leading)
                        Spacer(minLength: Kit.Space.small)
                        if on { Image(systemName: "checkmark").font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.accent) }
                    }
                    .frame(minHeight: Kit.touch).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
                .accessibilityIdentifier(optionId?(o.value) ?? "")
            }
        }
    }
}

/// The symbol a settings page is known by, on a tile of its own colour: the eye finds the page by it before it has read a word.
struct SettingsTile: View {
    let symbol: String
    let tint: Color
    @ScaledMetric(relativeTo: .body) private var side = SettingsMetric.tile
    var body: some View {
        let s = min(side, 46)
        Image(systemName: symbol).font(.system(size: s * 0.52, weight: .semibold)).foregroundStyle(.white)
            .frame(width: s, height: s)
            .background(tint, in: RoundedRectangle(cornerRadius: s * 0.26, style: .continuous))
            .accessibilityHidden(true)
    }
}

/// A link to another page, with what is set there now at its end.
struct SettingsLink<Detail: View>: View {
    let page: String
    let symbol: String
    let tint: Color
    let title: String
    var value = ""
    var highlighted = false
    let id: String
    @ViewBuilder var detail: () -> Detail
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        NavigationLink(value: DPage(name: page)) {
            HStack(spacing: Kit.Space.medium) {
                SettingsTile(symbol: symbol, tint: tint)
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    Text(title).font(Kit.TypeRole.row).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                    if size.isAccessibilitySize, !value.isEmpty { worth }
                    detail()
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if !size.isAccessibilitySize, !value.isEmpty { worth.lineLimit(1).layoutPriority(-1) }
                Image(systemName: "chevron.forward").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true)
            }
            .multilineTextAlignment(.leading)
            .settingsRow(highlighted: highlighted)
            .contentShape(Rectangle())
        }
        .buttonStyle(KitRowPress())
        .accessibilityIdentifier(id)
    }
    private var worth: some View { Text(value).font(Kit.TypeRole.detail).monospacedDigit().foregroundStyle(Kit.secondary) }
}
extension SettingsLink where Detail == EmptyView {
    init(page: String, symbol: String, tint: Color, title: String, value: String = "", highlighted: Bool = false, id: String) {
        self.init(page: page, symbol: symbol, tint: tint, title: title, value: value, highlighted: highlighted, id: id) { EmptyView() }
    }
}

/// What an expert needs now and then: closed until asked for.
struct DSettingsAdvancedCard<Content: View>: View {
    let title: String
    let count: Int?
    let id: String
    @Binding var isOpen: Bool
    @ViewBuilder let content: () -> Content
    @Environment(\.accessibilityReduceMotion) private var still

    var body: some View {
        DSettingsCard {
            Button {
                if still { isOpen.toggle() } else { withAnimation(Kit.Motion.move) { isOpen.toggle() } }
            } label: {
                HStack(spacing: Kit.Space.small) {
                    Text(title).font(Kit.TypeRole.row).foregroundStyle(Kit.ink)
                    Spacer(minLength: Kit.Space.small)
                    if let count, count > 0 { Text(count, format: .number).font(Kit.TypeRole.detail).monospacedDigit().foregroundStyle(Kit.secondary) }
                    Image(systemName: "chevron.down").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary)
                        .rotationEffect(.degrees(isOpen ? 180 : 0)).accessibilityHidden(true)
                }
                .settingsRow().contentShape(Rectangle())
            }
            .buttonStyle(KitRowPress())
            .accessibilityAddTraits(.isButton)
            .accessibilityValue(Tr.k(isOpen ? "settings.lang.on" : "settings.lang.off"))
            .accessibilityIdentifier(id)
            if isOpen {
                SettingsLine()
                content()
            }
        }
    }
}

/// A settings page: its groups in a column on the ground, under the system's own bar.
struct SettingsPage<Content: View>: View {
    @ViewBuilder let content: () -> Content
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Kit.Space.large) { content() }
                .padding(.horizontal, Kit.Space.gutter).padding(.top, Kit.Space.small).padding(.bottom, Kit.Space.section)
                .frame(maxWidth: SettingsMetric.column, alignment: .leading)
                .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.immediately)
        .background(Kit.ground)
    }
}

extension View {
    /// The system's bar with the system's title, which is large where the page begins and small once it scrolls. Back, the pane's close and the
    /// sidebar's button are those of every other page (DuoLeading, BarLeading).
    func settingsBar(_ title: String, large: Bool = false) -> some View { modifier(SettingsBar(title: title, large: large)) }
}

private struct SettingsBar: ViewModifier {
    let title: String
    let large: Bool
    @Environment(\.dismiss) private var dismiss
    @Environment(\.barEdge) private var barEdge
    @Environment(\.duoClose) private var close
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    func body(content: Content) -> some View {
        content.navigationTitle(Text(title)).navigationBarTitleDisplayMode(large ? .large : .inline)
            .navigationBarBackButtonHidden(barEdge == nil || close != nil || BarLeading.first(deck))
            .toolbar {
                if barEdge != nil {
                    if let close { BarClose(act: close) } else { BarLeading(deck: deck) }
                } else if close != nil || deck?.wide != true || !BarLeading.first(deck) || deck?.sidebarShown == false {
                    ToolbarItem(placement: .topBarLeading) { DuoLeading { dismiss() } }
                }
                if DataClient.shared.streamer { ToolbarItem(placement: .topBarTrailing) { StreamerBadge(compact: true) } }
            }
    }
}
