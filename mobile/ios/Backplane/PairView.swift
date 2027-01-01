import SwiftUI
import UIKit

struct PairActionStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    @Environment(\.accessibilityReduceMotion) private var still
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity, minHeight: 48)
            .padding(.horizontal, Kit.Space.gutter)
            .foregroundStyle(enabled ? Kit.onAccent : Kit.tertiary)
            .background(enabled ? Kit.accentFill : Kit.well, in: RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
            .opacity(configuration.isPressed ? 0.72 : 1)
            .scaleEffect(configuration.isPressed && !still ? 0.98 : 1)
            .animation(still ? nil : Kit.Motion.quick, value: configuration.isPressed)
            .contentShape(RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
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
