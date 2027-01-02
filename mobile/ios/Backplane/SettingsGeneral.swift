import SwiftUI

// Settings, General: how the app looks and reads on this phone, and what it hides while someone watches.

struct SettingsGeneralPage: View {
    @Bindable var client: DataClient
    @Bindable var settings: AppSettings
    let lit: (String) -> Bool

    var body: some View {
        DSettingsCard(Tr.t("Appearance")) {
            DSettingsBlockRow(title: Tr.t("Theme"), highlighted: lit("theme")) { SettingsThemeChoice(settings: settings) }.id("theme")
            SettingsLine()
            DSettingsBlockRow(title: Tr.t("Text size"), highlighted: lit("textsize")) { SettingsTextSizeChoice(settings: settings) }.id("textsize")
            SettingsLine()
            DSettingsBlockRow(title: Tr.k("settings.lang"), highlighted: lit("language")) {
                SettingsChoice(options: [(Tr.k("settings.lang.auto"), "auto"), (Tr.k("settings.lang.en"), "en"), (Tr.k("settings.lang.ja"), "ja"), (Tr.k("settings.lang.es"), "es")],
                               value: $settings.lang)
                    .accessibilityElement(children: .contain).accessibilityIdentifier("settings.lang")
            }
            .id("language")
        }
        DSettingsCard(Tr.k("settings.privacy"),
                      footer: [Tr.k("mobile.streamer.note"), Tr.k("ios.streamer.activity"), client.focusHides ? Tr.k("surface.focus.hides.note") : ""].filter { !$0.isEmpty }.joined(separator: " ")) {
            SettingsToggle(title: Tr.k("gpui.streamer.mode"), highlighted: lit("streamer"), id: "settings.streamer",
                           on: Binding(get: { client.streamerOwn }, set: { client.setStreamer($0) }))
                .id("streamer")
        }
        DSettingsCard(Tr.k("android.viewerbg"), footer: Tr.k("gpui.viewerbg.note")) {
            SettingsViewerBackground(settings: settings, highlighted: lit("viewerbg")).id("viewerbg")
        }
        if !client.streamer && client.has("browserstart") {
            DataBrowserStartSection(client: client, highlighted: lit("browser")).id("browser")
        }
    }
}

struct SettingsThemeChoice: View {
    @Bindable var settings: AppSettings
    var body: some View {
        SettingsChoice(options: [(Tr.t("System"), "system"), (Tr.t("Light"), "light"), (Tr.t("Dark"), "dark")], value: $settings.appearance)
            .accessibilityElement(children: .contain).accessibilityIdentifier("settings.appearance.mode")
    }
}

struct SettingsTextSizeChoice: View {
    @Bindable var settings: AppSettings
    var body: some View {
        SettingsChoice(options: [(Tr.t("System"), "system"), (streamed("S"), "s"), (streamed("M"), "m"), (streamed("L"), "l"), (streamed("XL"), "xl")], value: $settings.textSize)
            .accessibilityElement(children: .contain).accessibilityIdentifier("settings.textsize")
    }
}

/// Behind Mech parts and the 3D board: auto, light, dark, or a colour of one's own.
struct SettingsViewerBackground: View {
    @Bindable var settings: AppSettings
    var highlighted = false
    private var colour: Binding<Color> {
        Binding(get: {
            let (r, g, b) = ViewerBackdrop.unit(ViewerBackdrop.parse(settings.viewerBgCustom) ?? ViewerBackdrop.defaultCustom)
            return Color(.sRGB, red: Double(r), green: Double(g), blue: Double(b))
        }, set: { c in
            var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
            guard UIColor(c).getRed(&r, green: &g, blue: &b, alpha: &a) else { return }
            func byte(_ x: CGFloat) -> UInt32 { UInt32((min(max(x, 0), 1) * 255).rounded()) }
            settings.viewerBgCustom = ViewerBackdrop.hex(byte(r) << 16 | byte(g) << 8 | byte(b))
            settings.viewerBg = "custom"
        })
    }
    var body: some View {
        DSettingsBlockRow(title: nil, highlighted: highlighted) {
            SettingsChoice(options: [(Tr.k("ios.viewerbg.auto"), "auto"), (Tr.k("settings.theme.light"), "light"), (Tr.k("settings.theme.dark"), "dark"), (Tr.k("ios.viewerbg.custom"), "custom")],
                           value: $settings.viewerBg)
                .accessibilityElement(children: .contain).accessibilityIdentifier("settings.viewerbg")
        }
        if settings.viewerBg == "custom" {
            SettingsLine()
            ColorPicker(selection: colour, supportsOpacity: false) { SettingsLabel(title: Tr.k("ios.viewerbg.color")) }
                .accessibilityIdentifier("settings.viewerbg.color").settingsRow()
        }
    }
}
