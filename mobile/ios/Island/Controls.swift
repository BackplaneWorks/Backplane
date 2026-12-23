import AppIntents
import SwiftUI
import WidgetKit

// Control Center, the Lock Screen's two corners and the Action button (iOS 18): the same presses as the shortcuts.
@available(iOS 18.0, *)
struct SurfaceControls {
    @WidgetBundleBuilder var body: some Widget {
        TalkControl()
        NeedsControl()
    }
}
@available(iOS 18.0, *)
struct TalkControl: ControlWidget {
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "talk.control") { ControlWidgetButton(action: TalkIntent()) { Label(Tr.k("surface.talk"), systemImage: "mic.fill") } }
            .displayName("Talk to Backplane").description("Opens Backplane and starts listening.")
    }
}
@available(iOS 18.0, *)
struct NeedsControl: ControlWidget {
    struct Count: ControlValueProvider {
        var previewValue: Int { 0 }
        func currentValue() async throws -> Int { await SurfaceHubs.overview().pendingCount }
    }
    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: "needs.control", provider: Count()) { n in
            ControlWidgetButton(action: OpenNeedsIntent()) { Label { Text(n > 0 ? Tr.surface_needs_count(n: n) : Tr.k("surface.needs.none")) } icon: { Image(systemName: n > 0 ? "hand.raised.fill" : "checkmark.circle") } }.tint(.orange)
        }.displayName("Needs you").description("How many requests wait for you.")
    }
}
