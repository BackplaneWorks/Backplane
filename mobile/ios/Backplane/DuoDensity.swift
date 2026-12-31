import SwiftUI

// Short screens: a folded Duo's cover (678 pt high), the unfolded one on its side (626 pt), a small phone. There the bars above and under what is
// read took a third of the height. `duoDense` tells a view to say the same in fewer rows; no press area goes under 44 pt for it, and at the
// accessibility text sizes the views keep their roomy form. A regular phone (852 pt and up) and an upright unfolded Duo are never dense.

enum DuoDensity {
    static let shortScreen: CGFloat = 760
    /// By the screen's height with its safe areas, never what the keyboard or a strip leaves of it.
    static func dense(screenHeight: CGFloat) -> Bool { screenHeight > 0 && screenHeight < shortScreen }
    /// A dense composer keeps its field and buttons on one line from here.
    static let composerLine: CGFloat = 400
    /// The home's head holds the machine, four buttons and the crew from here.
    static let headWithCrew: CGFloat = 430
}

private struct DuoDenseKey: EnvironmentKey { static let defaultValue = false }
extension EnvironmentValues {
    /// Set by DuoWorkspace for each of its parts; false where nothing set it.
    var duoDense: Bool { get { self[DuoDenseKey.self] } set { self[DuoDenseKey.self] = newValue } }
}

/// A square button of a dense bar: the icon alone, its word for VoiceOver.
struct DuoBarIcon: View {
    let name: String
    var color = BackplaneDesign.dim
    var body: some View {
        Image(systemName: name).font(.system(size: 17, weight: .medium)).foregroundStyle(color)
            .frame(width: 44, height: 44).contentShape(Rectangle())
    }
}

/// A dense page's head: one 44 pt row in place of the system's bar, the title at its leading edge as on the desktop.
struct DuoBar<Title: View, Tools: View>: View {
    let back: () -> Void
    @ViewBuilder let title: () -> Title
    @ViewBuilder let tools: () -> Tools
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    private var sideButton: Bool { deck?.wide == true && deck?.sidebarShown == false && deck?.railShown != true }
    private var backButton: Bool { deck?.wide != true || (deck?.depth ?? 0) > 1 }
    var body: some View {
        HStack(spacing: 0) {
            if sideButton { DuoSidebarToggle().frame(width: 44) }
            if backButton {
                Button(action: back) { DuoBarIcon(name: "chevron.left", color: BackplaneDesign.text) }
                    .accessibilityLabel(Tr.t("Back")).accessibilityIdentifier("data.back")
            }
            title().frame(maxWidth: .infinity, alignment: .leading).padding(.leading, sideButton || backButton ? 2 : 12)
            tools().fixedSize()
        }
        .buttonStyle(.plain).frame(minHeight: 44).padding(.trailing, 4)
        .background(BackplaneDesign.panel.ignoresSafeArea(edges: [.top, .horizontal]))
        .overlay(alignment: .bottom) { DLine() }
    }
}
