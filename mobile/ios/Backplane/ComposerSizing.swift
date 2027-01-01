import Foundation

/// Pure sizing math for `UIKitField` (`UITextView` composer), kept free of UIKit so unit tests can verify width sanitization,
/// clamping, and scroll-enable decisions without mutating view state during SwiftUI's `sizeThatFits` pass.
enum ComposerSizing {
    static let defaultWidth: CGFloat = 280
    enum Mode { case regular, compact, expanded }
    static let fastByteThreshold: Int = 600

    struct Result: Equatable {
        let width: CGFloat
        let height: CGFloat
        let scrollEnabled: Bool
    }

    /// Resolves a usable positive finite width for measuring text layout.
    /// SwiftUI frequently probes `sizeThatFits` with `nil`, `0`, or `.infinity`; using those directly causes
    /// degenerate wrapping (height exploding at width 0) and layout oscillation.
    static func resolveWidth(proposed: CGFloat?, currentBoundsWidth: CGFloat, fallback: CGFloat = defaultWidth) -> CGFloat {
        if let w = proposed, w.isFinite, w > 1 { return w }
        if currentBoundsWidth.isFinite, currentBoundsWidth > 1 { return currentBoundsWidth }
        return fallback
    }

    /// Computes clamped composer height (`minLines = 1` .. `maxLines`) and whether scrolling should be enabled.
    static func measure(
        width: CGFloat,
        fitHeight: CGFloat,
        lineHeight: CGFloat,
        insetVertical: CGFloat,
        utf8Count: Int,
        fast: Bool,
        mode: Mode = .regular, proposedHeight: CGFloat? = nil
    ) -> Result {
        let safeLine = lineHeight.isFinite && lineHeight > 0 ? lineHeight : 20
        let safeInset = insetVertical.isFinite && insetVertical >= 0 ? insetVertical : 0
        let minH = ceil(safeLine + safeInset)
        // A compact draft leaves the transcript in view even at accessibility sizes.
        // Always show one complete line, however large the reader's font.
        let maxLines = mode == .compact ? (safeLine > 30 ? 1 : 2) : 5
        let maxH = ceil(safeLine * CGFloat(maxLines) + safeInset)
        if mode == .expanded {
            let available = proposedHeight.flatMap { $0.isFinite && $0 > 0 ? $0 : nil } ?? maxH
            return Result(width: width, height: max(minH, available), scrollEnabled: true)
        }
        if fast, utf8Count > fastByteThreshold {
            return Result(width: width, height: maxH, scrollEnabled: true)
        }
        let safeFit = fitHeight.isFinite && fitHeight > 0 ? fitHeight : minH
        let h = min(max(ceil(safeFit), minH), maxH)
        let scroll = safeFit > maxH + 1
        return Result(width: width, height: h, scrollEnabled: scroll)
    }
}
