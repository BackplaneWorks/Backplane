import SwiftUI

// The dock's second direction, for the blind comparison: no line over the composer at all. What waits, runs or asks is a badge in the row, and its one-press
// action stands where the mic is while nothing is written. In a Debug build only, with BACKPLANE_CHAT=badge; the shipped app has no such switch.

enum ChatDirection {
    #if DEBUG
    static let badge = ProcessInfo.processInfo.environment["BACKPLANE_CHAT"] == "badge"
    #else
    static let badge = false
    #endif
}

/// The most urgent thing's symbol and how many things there are in all. A press opens the sheet at that thing.
struct ConversationBadge: View {
    let symbol: String
    let tint: Color
    let count: Int
    let spoken: String
    let open: () -> Void
    var body: some View {
        Button(action: open) {
            HStack(spacing: 3) {
                Image(systemName: symbol).imageScale(.small)
                if count > 1 { Text(verbatim: "\(count)").monospacedDigit() }
            }
            .font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(tint)
            .padding(.horizontal, 8).frame(minWidth: 32, minHeight: 28)
            .background(Kit.well, in: Capsule())
            .frame(minWidth: Kit.touch).dTapArea(height: ComposerShape.item)
        }
        .buttonStyle(.plain).dChromeCap()
        .accessibilityLabel(streamed(spoken)).accessibilityHint(Tr.k("conversation.line.hint")).accessibilityIdentifier("conversation.line")
    }
}
