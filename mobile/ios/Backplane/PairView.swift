import SwiftUI
import UIKit

struct PairActionStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .dui(16, weight: .semibold)
            .frame(maxWidth: .infinity, minHeight: 48)
            .foregroundStyle(enabled ? BackplaneDesign.onAccent : BackplaneDesign.faint)
            .background(enabled ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
            .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(enabled ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
            .opacity(configuration.isPressed ? 0.7 : 1)
            .contentShape(RoundedRectangle(cornerRadius: DRadius.control))
    }
}

/// Entry wrapper preserving the existing `PairView` signature while presenting the redesigned `OnboardingView` flow.
struct PairView: View {
    let link: String
    let done: (String) -> Void
    var status: String = ""
    var repair = false
    var adding = false
    var onDemo: (() -> Void)? = nil
    var onEnterprise: (() -> Void)? = nil

    init(link: String, status: String = "", repair: Bool = false, adding: Bool = false, onDemo: (() -> Void)? = nil, onEnterprise: (() -> Void)? = nil, done: @escaping (String) -> Void) {
        self.link = link
        self.status = status
        self.repair = repair
        self.adding = adding
        self.onDemo = onDemo
        self.onEnterprise = onEnterprise
        self.done = done
    }

    var body: some View {
        OnboardingView(
            client: DataClient.shared,
            link: link,
            status: status,
            repair: repair,
            adding: adding,
            onDemo: onDemo,
            onComplete: done
        )
    }
}
