import SwiftUI

// The editors beside a thread, as the desktop's rail names them: an icon over its word for each, all in one row with the pane's close button.
// It stands where the viewer had a title bar and a strip of words under it, so the drawing gets that height.

enum DuoEditorIcon {
    static func symbol(_ tab: String) -> String {
        switch tab {
        case "Board": "cpu"
        case "Schematic": "point.topleft.down.to.point.bottomright.curvepath"
        case "3D": "cube"
        case "Mech": "wrench.adjustable"
        case "Gerbers": "square.3.layers.3d"
        case "System": "rectangle.connected.to.line.below"
        case "Split": "rectangle.split.2x1"
        case "Files": "folder"
        case "Diff": "plus.forwardslash.minus"
        case "Review": "checkmark.circle"
        case "Browser": "globe"
        case "Terminal": "terminal"
        case "Render": "camera.aperture"
        default: "square.grid.2x2"
        }
    }
}

/// One editor's tab: the desktop rail's look, laid flat. At the accessibility text sizes the strip keeps its words alone (DataViewer).
struct DuoEditorTab: View {
    let tab: String
    let label: String
    let active: Bool
    var disabled = false
    var badge: DViewerRailBadge?
    private var ink: Color { active ? BackplaneDesign.accent : disabled ? BackplaneDesign.faint : BackplaneDesign.dim }
    var body: some View {
        VStack(spacing: 2) {
            Image(systemName: DuoEditorIcon.symbol(tab)).font(.system(size: 15, weight: active ? .semibold : .medium)).frame(height: 19)
                .overlay(alignment: .topTrailing) { if let badge { DViewerRailBadgeView(badge: badge).scaleEffect(0.8).fixedSize().offset(x: 14, y: -3) } }
            Text(label).font(.system(size: 10, weight: active ? .semibold : .medium)).lineLimit(1).fixedSize()
        }
        .foregroundStyle(ink)
        .padding(.horizontal, 4).frame(minWidth: 44, minHeight: 44)
        .overlay(alignment: .bottom) { Rectangle().fill(active ? BackplaneDesign.accent : .clear).frame(height: 2) }
        .contentShape(Rectangle())
    }
}
