import SwiftUI
import UIKit

// The desktop's colours by its names: Light when the system is light, Workbench (native/gpui/src/themes/cockpit.json) when it is dark. Dynamic colours keep
// the device's Appearance setting effective on every screen.
enum BackplaneDesign {
    static func color(_ light: UInt32, _ dark: UInt32) -> Color {
        Color(uiColor: UIColor { traits in
            let rgb = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: CGFloat((rgb >> 16) & 255) / 255,
                           green: CGFloat((rgb >> 8) & 255) / 255,
                           blue: CGFloat(rgb & 255) / 255, alpha: 1)
        })
    }
    static let background = color(0xfafaf8, 0x000000)
    static let panel = color(0xf1f0ec, 0x0d0e10)
    static let raised = color(0xe8e7e2, 0x181a1d)
    static let secondaryText = color(0x595b61, 0xa6aab0)
    static let line = color(0xd3d1ca, 0x25272c)
    static let accent = color(0x1f6fd1, 0xff6a00)
    static let accentText = color(0x205da8, 0xff6a00)
    static let onAccent = color(0xffffff, 0x190800)
    static let view = color(0xf5f4ef, 0x050506)
    static let text = color(0x1b1d21, 0xecedee)
    static let dim = color(0x5b6068, 0xa6aab0)
    static let faint = color(0x72777f, 0x8a8f98)
    static let ok = color(0x1c8550, 0x58c28a)
    static let warn = color(0x9a6700, 0xe3b341)
    static let bad = color(0xc93434, 0xf06a6a)
}

// Plain, square rows retain native List swipe and accessibility behaviour.
struct BackplaneListSurface: ViewModifier {
    func body(content: Content) -> some View {
        content.listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(BackplaneDesign.background)
    }
}
