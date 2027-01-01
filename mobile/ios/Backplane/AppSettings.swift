import SwiftUI
import UIKit

// Settings about this device: kept in UserDefaults, applied at once without a hub round trip.
@MainActor
@Observable
final class AppSettings {
    static let shared = AppSettings()
    @ObservationIgnored private let d = UserDefaults.standard

    // "system", "light" or "dark"
    var appearance: String { didSet { d.set(appearance, forKey: "app.appearance") } }
    // "auto" (the system's language), "en", "ja" or "es": what the app shows (Tr.lang), changed at once
    var lang: String { didSet { d.set(lang, forKey: "app.lang"); Tr.lang = Tr.resolve(lang) } }
    // the 3D viewers' background, Mech and 3D board alike (docs/VIEWER-BACKGROUND.md): auto, light, dark or custom,
    // and the custom colour "#rrggbb"; this device only
    var viewerBg: String { didSet { d.set(viewerBg, forKey: "app.viewer_bg") } }
    var viewerBgCustom: String { didSet { d.set(viewerBgCustom, forKey: "app.viewer_bg_custom") } }
    @ObservationIgnored let langPreview: Bool
    var haptics: Bool { didSet { d.set(haptics, forKey: "app.haptics") } }
    // text size on this device: "system" (follow iOS) or a step from "xs" to "xxxl"; applied to the whole app at once
    var textSize: String { didSet { d.set(textSize, forKey: "app.textSize") } }
    // alerts and their sound on this phone (the hub's own policy, what it alerts for, is a hub setting)
    var alerts: Bool { didSet { d.set(alerts, forKey: "app.alerts") } }
    var alertSound: Bool { didSet { d.set(alertSound, forKey: "app.alertSound") } }

    private init() {
        let forced = d.string(forKey: "BackplaneLang")
        langPreview = forced == "ja" || forced == "en" || forced == "es"
        lang = langPreview ? forced! : (d.string(forKey: "app.lang") ?? "auto")
        appearance = d.string(forKey: "app.appearance") ?? "system"
        let vb = d.string(forKey: "app.viewer_bg") ?? "auto"
        viewerBg = ViewerBackdrop.modes.contains(vb) ? vb : "auto"
        viewerBgCustom = d.string(forKey: "app.viewer_bg_custom").flatMap(ViewerBackdrop.parse).map(ViewerBackdrop.hex) ?? ViewerBackdrop.hex(ViewerBackdrop.defaultCustom)
        haptics = d.object(forKey: "app.haptics") as? Bool ?? true
        textSize = d.string(forKey: "app.textSize") ?? "system"
        alerts = d.object(forKey: "app.alerts") as? Bool ?? true
        alertSound = d.object(forKey: "app.alertSound") as? Bool ?? true
        Tr.lang = Tr.resolve(lang)
    }

    static let textSteps: [(tag: String, size: DynamicTypeSize)] = [("xs", .xSmall), ("s", .small), ("m", .medium), ("l", .large), ("xl", .xLarge), ("xxl", .xxLarge), ("xxxl", .xxxLarge)]
    var dynamicType: DynamicTypeSize? { Self.textSteps.first { $0.tag == textSize }?.size }

    /// the viewers' background now, for the app's resolved theme
    func viewerBackdrop(dark: Bool) -> ViewerBackdrop {
        ViewerBackdrop.resolve(viewerBg, custom: ViewerBackdrop.parse(viewerBgCustom) ?? ViewerBackdrop.defaultCustom, dark: dark)
    }

    var colorScheme: ColorScheme? {
        appearance == "light" ? .light : appearance == "dark" ? .dark : nil
    }
}

// A tap's feedback, unless it is switched off (read straight from the
// defaults: the plot view calls it off the main actor)
enum Haptics {
    static var on: Bool { UserDefaults.standard.object(forKey: "app.haptics") as? Bool ?? true }

    static func impact(_ style: UIImpactFeedbackGenerator.FeedbackStyle = .medium) {
        guard UserDefaults.standard.object(forKey: "app.haptics") as? Bool ?? true else { return }
        UIImpactFeedbackGenerator(style: style).impactOccurred()
    }

    static func success() { notify(.success) }

    static func notify(_ kind: UINotificationFeedbackGenerator.FeedbackType) {
        guard UserDefaults.standard.object(forKey: "app.haptics") as? Bool ?? true else { return }
        UINotificationFeedbackGenerator().notificationOccurred(kind)
    }
}

// Applies this device's text size to everything under it; "system" leaves iOS's own setting alone.
struct TextSizeModifier: ViewModifier {
    let size: DynamicTypeSize?
    func body(content: Content) -> some View {
        if let size { content.dynamicTypeSize(size) } else { content }
    }
}
