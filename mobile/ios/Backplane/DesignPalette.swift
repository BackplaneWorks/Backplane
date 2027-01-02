import Foundation

// The redesigned screens' colours as numbers, so a test can hold them to their contrast (DesignPaletteTests). No SwiftUI here.
// Each has a light and a dark value, and one of each for Increase Contrast. Text colours reach 4.5:1 on every surface, and 7:1 with
// Increase Contrast. The hues are BackplaneDesign's.

struct KitTone: Equatable {
    let light: UInt32, dark: UInt32, strongLight: UInt32, strongDark: UInt32
    init(_ light: UInt32, _ dark: UInt32, _ strongLight: UInt32, _ strongDark: UInt32) {
        self.light = light; self.dark = dark; self.strongLight = strongLight; self.strongDark = strongDark
    }
    func value(dark isDark: Bool, strong: Bool) -> UInt32 { isDark ? (strong ? strongDark : dark) : (strong ? strongLight : light) }
}

enum KitPalette {
    // surfaces, back to front
    static let ground = KitTone(0xf1f0ec, 0x0d0f12, 0xf1f0ec, 0x000000)
    static let card = KitTone(0xffffff, 0x171b21, 0xffffff, 0x14171c)
    static let well = KitTone(0xe8e7e2, 0x222731, 0xe8e7e2, 0x222731)
    /// Stands on a well: the chosen part of a switch. Lighter than the well in both looks.
    static let raised = KitTone(0xffffff, 0x3d4655, 0xffffff, 0x4a5466)
    static let hairline = KitTone(0xdedcd5, 0x2a303a, 0x72777f, 0x8a93a3)
    // text and symbols
    static let ink = KitTone(0x1b1d21, 0xe6e9ee, 0x000000, 0xffffff)
    static let secondary = KitTone(0x55585f, 0xb7bec9, 0x3a3d42, 0xdde2ea)
    static let tertiary = KitTone(0x5b6068, 0x98a1b0, 0x43474e, 0xc6ccd6)
    static let accent = KitTone(0x205da8, 0x5fb3ff, 0x154680, 0x9bd0ff)
    static let good = KitTone(0x17693f, 0x58c28a, 0x0f4e2e, 0x8edfb3)
    static let warn = KitTone(0x7d5400, 0xe3b341, 0x5b3d00, 0xf3cf78)
    static let bad = KitTone(0xb42a2a, 0xf47c7c, 0x8c1c1c, 0xffaaaa)
    // filled buttons and what is written on them
    static let accentFill = KitTone(0x1f6fd1, 0x5fb3ff, 0x154680, 0x9bd0ff)
    static let onAccent = KitTone(0xffffff, 0x06121f, 0xffffff, 0x06121f)
    static let badFill = KitTone(0xb42a2a, 0xf47c7c, 0x8c1c1c, 0xffaaaa)
    static let onBad = KitTone(0xffffff, 0x2a0606, 0xffffff, 0x2a0606)

    static let surfaces = [ground, card, well]
    static let texts: [(name: String, tone: KitTone)] = [
        ("ink", ink), ("secondary", secondary), ("tertiary", tertiary), ("accent", accent), ("good", good), ("warn", warn), ("bad", bad)]
    static let fills: [(name: String, text: KitTone, fill: KitTone)] = [("accent", onAccent, accentFill), ("bad", onBad, badFill)]

    /// WCAG 2 contrast of two sRGB colours, 1 to 21.
    static func contrast(_ a: UInt32, _ b: UInt32) -> Double {
        let x = luminance(a), y = luminance(b)
        return (max(x, y) + 0.05) / (min(x, y) + 0.05)
    }
    private static func luminance(_ rgb: UInt32) -> Double {
        func part(_ shift: UInt32) -> Double {
            let v = Double((rgb >> shift) & 255) / 255
            return v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    }
}
