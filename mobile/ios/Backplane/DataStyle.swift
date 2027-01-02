import SwiftUI

// The data app's pieces in the desktop client's language (native/gpui, assets/web/style.css): 1 px lines, flat panels, one accent; on the phone a little rounder
// (controls 10, cards 12, sheets 16) with the system face for interface text, mono kept for code, paths, ids, meta lines and the small uppercase labels.
// The same as the Android app's DBar, DBtn, DField, DDot and DLine (DataViews.kt).

private struct DMonoFont: ViewModifier {
    @ScaledMetric private var size: CGFloat
    private let bold: Bool
    init(size: CGFloat, bold: Bool) { _size = ScaledMetric(wrappedValue: size, relativeTo: .footnote); self.bold = bold }
    func body(content: Content) -> some View { content.font(.mono(size: size, weight: bold ? .bold : .regular)) }
}

private struct DUiFont: ViewModifier {
    @ScaledMetric private var size: CGFloat
    private let weight: Font.Weight
    init(size: CGFloat, weight: Font.Weight) { _size = ScaledMetric(wrappedValue: size, relativeTo: .footnote); self.weight = weight }
    func body(content: Content) -> some View { content.font(.system(size: size, weight: weight)) }
}

/// The phone's corner radii (10 for buttons/fields, 14 for cards, 16 for sheets, 6 for a pill inside a line of text).
enum DRadius {
    static let pill: CGFloat = 6
    static let control: CGFloat = 10
    static let card: CGFloat = 14
    static let sheet: CGFloat = 16
}

extension View {
    /// JetBrains Mono at a desktop size, scaled with this phone's text size.
    func dmono(_ size: CGFloat = 13, bold: Bool = false) -> some View { modifier(DMonoFont(size: size, bold: bold)) }

    /// The system face for interface text (titles, sentences, the labels of controls), scaled with this phone's text size.
    func dui(_ size: CGFloat = 15, weight: Font.Weight = .regular) -> some View { modifier(DUiFont(size: size, weight: weight)) }

    /// A screen's bar: the panel colour, its title in mono, a square back arrow (`back: false` for the first screen of a sheet).
    func dataBar(_ title: String, back: Bool = true, subtitle: String? = nil, onSubtitleTap: (() -> Void)? = nil, subtitleId: String = "") -> some View {
        modifier(DBar(title: title, back: back, subtitle: subtitle, onSubtitleTap: onSubtitleTap, subtitleId: subtitleId))
    }

    /// A field: a 1 px box on the view colour, its corners rounded (`radius: DRadius.card` for a card); what is inside is clipped to them.
    func dbox(_ line: Color = BackplaneDesign.line, fill: Color = BackplaneDesign.view, radius: CGFloat = DRadius.control) -> some View {
        background(fill).clipShape(RoundedRectangle(cornerRadius: radius)).overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(line, lineWidth: 1))
    }

    /// A sheet: on the panel colour, its corners rounded, and form-sized on unfolded/regular-width screens.
    @ViewBuilder func dataSheet() -> some View {
        if #available(iOS 18, *) {
            presentationBackground(BackplaneDesign.panel)
                .presentationCornerRadius(DRadius.sheet)
                .presentationSizing(.form)
        } else {
            presentationBackground(BackplaneDesign.panel)
                .presentationCornerRadius(DRadius.sheet)
        }
    }

    /// A row of a flat list: no insets, no separator, its own background.
    func dataRow(_ fill: Color = BackplaneDesign.panel) -> some View { modifier(DataRowGround(fill: fill)) }

    /// Cap chrome (chips, section labels, breadcrumbs, timestamps, tool/control rows) so content scales fully at XXXL Dynamic Type without breaking chrome.
    func dChromeCap() -> some View { dynamicTypeSize(...DynamicTypeSize.accessibility1) }
}

private struct DataRowGround: ViewModifier {
    let fill: Color
    @Environment(\.rowGround) private var ground
    func body(content: Content) -> some View { content.listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(ground ?? fill) }
}
private struct RowGroundKey: EnvironmentKey { static let defaultValue: Color? = nil }
extension EnvironmentValues {
    /// One ground for every `dataRow` and `DuoOpenRow` of a list, whatever colour each asks for; nil leaves them theirs.
    var rowGround: Color? { get { self[RowGroundKey.self] } set { self[RowGroundKey.self] = newValue } }
}

private struct DBar: ViewModifier {
    let title: String
    let back: Bool
    var subtitle: String? = nil
    var onSubtitleTap: (() -> Void)? = nil
    var subtitleId: String = ""
    @Environment(\.dismiss) private var dismiss
    @Environment(\.barEdge) private var barEdge
    @Environment(\.duoClose) private var close
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    func body(content: Content) -> some View {
        content.navigationBarTitleDisplayMode(.inline).navigationBarBackButtonHidden(back && (barEdge == nil || close != nil || BarLeading.first(deck)))
            .barGround()
            .toolbar {
                if DataClient.shared.streamer {
                    ToolbarItem(placement: .topBarTrailing) {
                        let font = UIFontMetrics.default.scaledFont(for: .systemFont(ofSize: 16, weight: .semibold))
                        let width = (streamed(title) as NSString).size(withAttributes: [.font: font]).width
                        StreamerBadge(compact: width > 100)
                    }.dflat()
                }
                if back, barEdge != nil {
                    // a bar at the side takes items with a word and a symbol; its Back is the system's own
                    if let close { BarClose(act: close) } else { BarLeading(deck: deck) }
                } else if back {
                    ToolbarItem(placement: .topBarLeading) {
                        DuoLeading { dismiss() }
                    }.dflat()
                }
                ToolbarItem(placement: .principal) {
                    if let sub = subtitle, !sub.isEmpty {
                        VStack(spacing: 1) {
                            Text(title).dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail)
                            if let tap = onSubtitleTap {
                                Button(action: tap) {
                                    HStack(spacing: 3) {
                                        Text(sub).dui(11, weight: .medium).foregroundStyle(BackplaneDesign.accent).lineLimit(1).truncationMode(.tail)
                                        Image(systemName: "chevron.right").font(.system(size: 8, weight: .semibold)).foregroundStyle(BackplaneDesign.accent.opacity(0.75))
                                    }
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(streamed(Tr.t("Open project home") + ": " + sub))
                                .accessibilityIdentifier(subtitleId.isEmpty ? "data.bar.project" : subtitleId)
                            } else {
                                Text(sub).dui(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail)
                            }
                        }
                        .dChromeCap()
                    } else {
                        Text(title).dui(16, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail).dChromeCap()
                    }
                }.dflat()
            }
    }
}

extension ToolbarContent {
    /// The bar's items without iOS 26's rounded glass behind them: the app's corners are square.
    /// Not in a bar at the side (`on: false`): its buttons stand in the system's glass.
    @ToolbarContentBuilder func dflat(_ on: Bool = true) -> some ToolbarContent {
        if #available(iOS 26, *) { sharedBackgroundVisibility(on ? .hidden : .automatic) } else { self }
    }
}

// the system's back arrow is hidden on every screen (DBar), which also takes the edge swipe away: this keeps it
extension UINavigationController: @retroactive UIGestureRecognizerDelegate {
    override open func viewDidLoad() { super.viewDidLoad(); interactivePopGestureRecognizer?.delegate = self }
    public func gestureRecognizerShouldBegin(_ g: UIGestureRecognizer) -> Bool {
        guard g === interactivePopGestureRecognizer else { return true }
        return viewControllers.count > 1 && transitionCoordinator == nil
    }
}

struct DDot: View {
    let color: Color
    var size: CGFloat = 6
    var body: some View { Rectangle().fill(color).frame(width: size, height: size) }
}

struct DLine: View {
    var body: some View { Rectangle().fill(BackplaneDesign.line).frame(height: 1) }
}

/// A row's dot as the desktop's sidebar draws it (gpui siderow.rs `dot_of`) from the hub's word (`status`): finished is the green dot; an older hub sends none and the turn's state decides.
struct DStatusDot: View {
    let thread: DThread
    var size: CGFloat = 7
    /// colour, round, hollow
    private var look: (Color, Bool, Bool) {
        switch thread.status {
        case "blocked": return (BackplaneDesign.bad, false, false)
        case "failed": return (BackplaneDesign.bad, false, true)
        case "stalled": return (BackplaneDesign.warn, false, false)
        case "active", "working": return (BackplaneDesign.accent, true, false)
        case "waiting", "monitoring": return (BackplaneDesign.accent.opacity(0.55), true, true)
        case "finished": return (BackplaneDesign.ok, true, false)
        case "":
            switch thread.state {
            case "working": return (BackplaneDesign.accent, true, false)
            case "asking": return (BackplaneDesign.bad, false, false)
            case "failed": return (BackplaneDesign.bad, false, true)
            default: return (BackplaneDesign.faint, true, false)
            }
        default: return (BackplaneDesign.faint, true, false)
        }
    }
    var body: some View {
        let l = look
        Group {
            if l.1 { if l.2 { Circle().stroke(l.0, lineWidth: 1.5) } else { Circle().fill(l.0) } }
            else { if l.2 { Rectangle().stroke(l.0, lineWidth: 1.5) } else { Rectangle().fill(l.0) } }
        }.frame(width: size, height: size)
    }
}
/// The STATE strip's word: the hub's when it sends one, else the turn's.
func dStatusWord(_ t: DThread) -> String { switch t.status { case "": dStateWord(t.state); case "active": "working"; case "blocked": "needs you"; default: t.status } }
func dStateWord(_ state: String) -> String {
    switch state { case "working": "working"; case "asking": "needs you"; case "failed": "failed"; default: "inactive" }
}
func dAgo(_ ms: Int) -> String {
    let s = max(0, Int(Date().timeIntervalSince1970) - ms / 1000)
    if ms <= 0 { return "" }; if s < 60 { return Tr.k("ios.ago.now") }; if s < 3600 { return Tr.ios_ago_m(n: String(s / 60)) }; if s < 86400 { return Tr.ios_ago_h(n: String(s / 3600)) }; return Tr.ios_ago_d(n: String(s / 86400))
}

/// The desktop's buttons: a solid accent one for the action of a screen, the rest a line on the raised colour.
struct DButton: ButtonStyle {
    var primary = false
    var danger = false
    /// smaller: a row drawn inside a card
    var compact = false
    var lines = 1
    /// lower than a press area, which then goes past it at the top and bottom (as dTapArea)
    var height: CGFloat?
    @Environment(\.isEnabled) private var enabled
    func makeBody(configuration: Configuration) -> some View {
        let solid = primary && enabled
        configuration.label.dui(compact ? 12 : 14, weight: .semibold).lineLimit(lines)
            .foregroundStyle(solid ? BackplaneDesign.onAccent : !enabled ? BackplaneDesign.faint : danger ? BackplaneDesign.bad : BackplaneDesign.text)
            .padding(.horizontal, compact ? 12 : 14).padding(.vertical, lines > 1 ? 6 : 0).frame(minHeight: height ?? (compact ? 36 : 44))
            .background(solid ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
            .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(solid ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
            .opacity(configuration.isPressed ? 0.7 : 1).frame(minHeight: height == nil ? nil : 44).contentShape(RoundedRectangle(cornerRadius: DRadius.control))
            .padding(.vertical, height.map { -max(0, 44 - $0) / 2 } ?? 0)
    }
}

/// Uppercase and faint, the desktop's small headings ("BOTS", "STATE", "MODEL").
struct DHeading: View {
    let text: String
    var body: some View { Text(text.uppercased()).dmono(11).foregroundStyle(BackplaneDesign.faint).dChromeCap() }
}

/// One of a few choices, side by side: the chosen one in accent.
struct DChoices<V: Hashable>: View {
    let options: [(label: String, value: V)]
    @Binding var value: V
    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(options, id: \.value) { o in
                    Button(streamed(o.label)) { value = o.value }.buttonStyle(DButton(primary: o.value == value)).accessibilityAddTraits(o.value == value ? .isSelected : [])
                }
            }
        }
    }
}

/// The working square beside its word, while the turn runs.
struct DWorkingRow: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var body: some View {
        HStack(spacing: 8) {
            DWorkingSquare(still: reduceMotion).frame(width: WorkingSquare.side, height: WorkingSquare.side)
            Text(Tr.t("Working…")).dui(14).foregroundStyle(BackplaneDesign.dim)
        }
        .padding(.vertical, 6)
        .accessibilityIdentifier("data.thinking")
    }
}

extension View {
    /// Extend only the paint below the dock. The keyboard still changes the
    /// proposed height of the controls and the scrolling viewport above them.
    func chatSurface(_ color: Color) -> some View {
        background { color.ignoresSafeArea(.all, edges: .bottom) }
    }
}
