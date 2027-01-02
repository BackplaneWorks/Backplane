import SwiftUI
import UIKit

// The shared pieces of the redesigned screens: type, spacing, surfaces, buttons, rows, status, motion and haptics.
//
//   One filled button per screen. Everything else is quiet, or in a menu, a swipe or a long press.
//   Depth comes from the ground and the cards on it, not from outlines. No box inside a box.
//   Status is a symbol and a word; colour only repeats it. Plain sentence case, no small capitals.
//   Mono is for code, paths, ids and numbers that line up. Words are in the system face, at the system's text styles.
//
// Text given to these pieces is already translated (Tr) and, where it names a person's things, passed through `streamed`.

enum Kit {
    // MARK: colour
    static func color(_ t: KitTone) -> Color {
        Color(uiColor: UIColor { traits in
            let rgb = t.value(dark: traits.userInterfaceStyle == .dark, strong: traits.accessibilityContrast == .high)
            return UIColor(red: CGFloat((rgb >> 16) & 255) / 255, green: CGFloat((rgb >> 8) & 255) / 255, blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }
    /// Behind everything.
    static let ground = color(KitPalette.ground)
    /// What lies on the ground: a card, a group of rows.
    static let card = color(KitPalette.card)
    /// Pressed, selected, or a field inside a card.
    static let well = color(KitPalette.well)
    /// Stands on a well: the chosen part of a switch.
    static let raised = color(KitPalette.raised)
    static let hairline = color(KitPalette.hairline)
    static let ink = color(KitPalette.ink)
    static let secondary = color(KitPalette.secondary)
    static let tertiary = color(KitPalette.tertiary)
    static let accent = color(KitPalette.accent)
    static let good = color(KitPalette.good)
    static let warn = color(KitPalette.warn)
    static let bad = color(KitPalette.bad)
    static let accentFill = color(KitPalette.accentFill)
    static let onAccent = color(KitPalette.onAccent)
    static let badFill = color(KitPalette.badFill)
    static let onBad = color(KitPalette.onBad)

    // MARK: spacing (a 4 pt step) and corners
    enum Space {
        static let hair: CGFloat = 2, tight: CGFloat = 4, small: CGFloat = 8, medium: CGFloat = 12, gutter: CGFloat = 16, large: CGFloat = 24, section: CGFloat = 32
    }
    enum Corner {
        /// A field or a picture inside a card; a card; a sheet or a floating bar.
        static let inner: CGFloat = 10, card: CGFloat = 18, sheet: CGFloat = 28
    }
    /// The least side of anything that is pressed.
    static let touch: CGFloat = 44

    // MARK: type (the system's text styles, so Dynamic Type is the system's too)
    enum TypeRole {
        static let screen = Font.largeTitle.weight(.bold)
        static let title = Font.title3.weight(.semibold)
        static let section = Font.headline
        static let row = Font.body
        static let rowStrong = Font.body.weight(.semibold)
        static let detail = Font.subheadline
        static let meta = Font.footnote
    }

    // MARK: motion
    enum Motion {
        /// A press, a toggle, a small change in place.
        static let quick = Animation.snappy(duration: 0.2)
        /// A card opens, a row leaves, a pane moves.
        static let move = Animation.smooth(duration: 0.32)
    }
}

extension View {
    /// `animation(_:value:)` that stays still with Reduce Motion.
    func kitAnimation<V: Equatable>(_ animation: Animation = Kit.Motion.quick, value: V) -> some View { modifier(KitAnimated(animation: animation, value: value)) }

    /// A card on the ground. It has no outline, except with Increase Contrast.
    func kitCard(padding: CGFloat = Kit.Space.gutter, corner: CGFloat = Kit.Corner.card) -> some View { modifier(KitCard(padding: padding, corner: corner)) }

    /// A bar or button that floats over scrolling content: the system's glass, its material before iOS 26. Never on a card or in a list.
    func kitFloating<S: InsettableShape>(in shape: S) -> some View { modifier(KitFloating(shape: shape)) }

    /// A native list as groups of rows on the ground; swipes, edit mode and VoiceOver stay the system's.
    func kitList() -> some View { listStyle(.insetGrouped).scrollContentBackground(.hidden).background(Kit.ground) }

    /// A row of `kitList`: on the card colour, or the well when it is the one open beside the list.
    func kitListRow(selected: Bool = false) -> some View {
        listRowBackground(selected ? Kit.well : Kit.card)
            .listRowSeparatorTint(Kit.hairline)
            .listRowInsets(EdgeInsets(top: 0, leading: Kit.Space.gutter, bottom: 0, trailing: Kit.Space.gutter))
    }

    /// The touch that goes with what happened, when `trigger` changes. Only for the person's own actions, never for an agent's.
    /// None with Haptics off in Settings.
    func kitHaptic<T: Equatable>(_ kind: KitHaptic, trigger: T) -> some View { sensoryFeedback(trigger: trigger) { _, _ in Haptics.on ? kind.feedback : nil } }
}

enum KitHaptic {
    /// Picked one of several; sent or answered; something with effect was stopped or removed; it did not work.
    case pick, sent, stopped, failed
    var feedback: SensoryFeedback {
        switch self {
        case .pick: .selection
        case .sent: .success
        case .stopped: .impact(weight: .medium)
        case .failed: .error
        }
    }
}

private struct KitAnimated<V: Equatable>: ViewModifier {
    let animation: Animation
    let value: V
    @Environment(\.accessibilityReduceMotion) private var still
    func body(content: Content) -> some View { content.animation(still ? nil : animation, value: value) }
}

private struct KitCard: ViewModifier {
    let padding: CGFloat
    let corner: CGFloat
    @Environment(\.colorSchemeContrast) private var contrast
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: corner, style: .continuous)
        content.padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Kit.card, in: shape)
            .overlay { if contrast == .increased { shape.strokeBorder(Kit.hairline, lineWidth: 1) } }
    }
}

private struct KitFloating<S: InsettableShape>: ViewModifier {
    let shape: S
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content.glassEffect(.regular.interactive(), in: shape)
        } else {
            content.background(.regularMaterial, in: shape).overlay { shape.strokeBorder(Kit.hairline, lineWidth: 0.5) }
        }
    }
}

// MARK: buttons

/// `filled` is the one action a screen is for. `tinted` is a second choice beside it. `plain` is a word that can be pressed.
struct KitButton: ButtonStyle {
    enum Kind { case filled, tinted, plain }
    var kind = Kind.tinted
    /// It stops, denies or deletes.
    var destructive = false
    /// As wide as it is given: in a card's row of answers, or at the foot of a sheet.
    var wide = false
    @Environment(\.isEnabled) private var enabled
    @Environment(\.accessibilityReduceMotion) private var still

    private var text: Color {
        guard enabled else { return Kit.tertiary }
        switch kind {
        case .filled: return destructive ? Kit.onBad : Kit.onAccent
        case .tinted: return destructive ? Kit.bad : Kit.ink
        case .plain: return destructive ? Kit.bad : Kit.accent
        }
    }
    private var fill: Color {
        switch kind {
        case .filled: return !enabled ? Kit.well : destructive ? Kit.badFill : Kit.accentFill
        case .tinted: return Kit.well
        case .plain: return .clear
        }
    }
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .multilineTextAlignment(.center)
            .foregroundStyle(text)
            .padding(.horizontal, kind == .plain ? Kit.Space.tight : Kit.Space.gutter)
            .padding(.vertical, Kit.Space.small)
            .frame(maxWidth: wide ? .infinity : nil, minHeight: Kit.touch)
            .frame(minWidth: Kit.touch)
            .background(fill, in: RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
            .contentShape(Rectangle())
            .opacity(configuration.isPressed ? 0.7 : 1)
            .scaleEffect(configuration.isPressed && !still ? 0.97 : 1)
            .animation(still ? nil : Kit.Motion.quick, value: configuration.isPressed)
    }
}
extension ButtonStyle where Self == KitButton {
    static var kitFilled: KitButton { KitButton(kind: .filled) }
    static var kitTinted: KitButton { KitButton(kind: .tinted) }
    static var kitPlain: KitButton { KitButton(kind: .plain) }
}

/// A row that is pressed as a whole: it darkens under the finger, as a system list row does.
struct KitRowPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.contentShape(Rectangle()).background(configuration.isPressed ? Kit.well : .clear)
    }
}

/// A symbol alone as a button. Its word is for VoiceOver and the large content viewer, which shows it under a long press at large text sizes.
struct KitIconButton: View {
    let symbol: String
    let label: String
    var tint: Color = Kit.ink
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: symbol).font(.body.weight(.medium)).foregroundStyle(tint)
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .frame(minWidth: Kit.touch, minHeight: Kit.touch).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityShowsLargeContentViewer { Label(label, systemImage: symbol) }
    }
}

/// A choice between a few things on one page. The system's segmented control is 32 pt high; this one is a full press. Where the words do not fit
/// side by side (a Duo's narrow sidebar, the accessibility text sizes) it is a menu, so none is cut.
struct KitSwitch: View {
    /// What is chosen, for VoiceOver.
    let label: String
    let items: [(id: String, title: String)]
    @Binding var chosen: String
    /// The accessibility id; each choice has it with its own after a dot.
    var id = ""
    var body: some View {
        ViewThatFits(in: .horizontal) { words; menu }
            .kitAnimation(value: chosen).kitHaptic(.pick, trigger: chosen)
            .accessibilityElement(children: .contain).accessibilityLabel(label).accessibilityIdentifier(id)
    }
    private var words: some View {
        HStack(spacing: 0) { ForEach(items, id: \.id) { word($0) } }.background(Kit.well, in: Capsule())
    }
    private func word(_ item: (id: String, title: String)) -> some View {
        let on = item.id == chosen
        return Button { chosen = item.id } label: {
            Text(verbatim: item.title).font(Kit.TypeRole.detail.weight(on ? .semibold : .medium)).foregroundStyle(on ? Kit.ink : Kit.secondary)
                .fixedSize().padding(.horizontal, Kit.Space.medium).frame(minWidth: 72, maxWidth: .infinity, minHeight: Kit.touch)
                .background { if on { Capsule().fill(Kit.raised).padding(3) } }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : []).accessibilityIdentifier(id + "." + item.id)
    }
    private var menu: some View {
        Menu {
            Picker(label, selection: $chosen) { ForEach(items, id: \.id) { Text(verbatim: $0.title).tag($0.id) } }
        } label: {
            HStack(spacing: Kit.Space.small) {
                Text(verbatim: items.first { $0.id == chosen }?.title ?? "").font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                Image(systemName: "chevron.up.chevron.down").font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).accessibilityHidden(true)
            }.frame(minHeight: Kit.touch).contentShape(Rectangle())
        }
    }
}

// MARK: status

/// What state a thread, run or job is in. Each has a symbol of its own shape, so colour is never the only sign.
enum KitStatus: Equatable {
    case needs, failed, running, waiting, done, idle
    var symbol: String {
        switch self {
        case .needs: "exclamationmark.bubble.fill"
        case .failed: "xmark.octagon.fill"
        case .running: "circle.dotted.circle"
        case .waiting: "clock"
        case .done: "checkmark.circle.fill"
        case .idle: "circle"
        }
    }
    var color: Color {
        switch self {
        case .needs, .failed: Kit.bad
        case .running: Kit.accent
        case .waiting: Kit.warn
        case .done: Kit.good
        case .idle: Kit.tertiary
        }
    }
    /// From the tone the hub sends with a row's word (bad, run, wait, ok).
    init(tone: String, failed: Bool = false) {
        switch tone {
        case "bad": self = failed ? .failed : .needs
        case "run": self = .running
        case "wait": self = .waiting
        case "ok": self = .done
        default: self = .idle
        }
    }
}

/// A status as its symbol and, unless the row says it already, its word.
struct KitStatusLabel: View {
    let status: KitStatus
    /// The translated word. VoiceOver always reads it.
    let word: String
    var showsWord = true
    var body: some View {
        HStack(spacing: Kit.Space.tight) {
            Image(systemName: status.symbol).imageScale(.small)
            if showsWord { Text(verbatim: word) }
        }
        .font(Kit.TypeRole.meta.weight(.medium))
        .foregroundStyle(status.color)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(word)
    }
}

// MARK: rows and sections

/// A section's head over a group of rows: its name, how many, and at most one action.
struct KitSectionHeader<Action: View>: View {
    let title: String
    var count: Int? = nil
    @ViewBuilder var action: () -> Action
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
            HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                Text(verbatim: title).font(Kit.TypeRole.section).foregroundStyle(Kit.ink)
                if let count { Text(verbatim: "\(count)").font(Kit.TypeRole.detail).monospacedDigit().foregroundStyle(Kit.tertiary) }
            }
            .accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
            Spacer(minLength: Kit.Space.small)
            action()
        }
        .textCase(nil)
    }
}
extension KitSectionHeader where Action == EmptyView {
    init(title: String, count: Int? = nil) { self.init(title: title, count: count) { EmptyView() } }
}

/// A row: a mark, a title over one line of detail, and something short at the end (a time, a count). At the accessibility text sizes the end
/// goes under the title, and nothing is cut.
struct KitRow<Leading: View, Detail: View>: View {
    let title: String
    /// Unread, or it needs the person.
    var strong = false
    var trailing: String = ""
    var titleLines = 2
    @ViewBuilder var leading: () -> Leading
    @ViewBuilder var detail: () -> Detail
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Kit.Space.medium) {
            leading()
            VStack(alignment: .leading, spacing: Kit.Space.hair) {
                HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                    Text(verbatim: title).font(strong ? Kit.TypeRole.rowStrong : Kit.TypeRole.row).foregroundStyle(Kit.ink)
                        .lineLimit(size.isAccessibilitySize ? nil : titleLines).multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if !size.isAccessibilitySize { end }
                }
                detail().font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(size.isAccessibilitySize ? nil : 1)
                if size.isAccessibilitySize { end }
            }
        }
        .padding(.vertical, Kit.Space.small + Kit.Space.hair)
        .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
        .contentShape(Rectangle())
    }
    @ViewBuilder private var end: some View {
        if !trailing.isEmpty {
            Text(verbatim: trailing).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.tertiary).lineLimit(1).fixedSize()
        }
    }
}
