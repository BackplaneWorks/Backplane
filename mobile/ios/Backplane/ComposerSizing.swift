import CoreGraphics

/// Pure sizing math for `UIKitField` (`UITextView` composer), kept free of UIKit so unit tests can verify width sanitization,
/// clamping, and scroll-enable decisions without mutating view state during SwiftUI's `sizeThatFits` pass.
enum ComposerSizing {
    static let defaultWidth: CGFloat = 280
    static let maxLines: Int = 5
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
        maxLines: Int = maxLines
    ) -> Result {
        let safeLine = lineHeight.isFinite && lineHeight > 0 ? lineHeight : 20
        let safeInset = insetVertical.isFinite && insetVertical >= 0 ? insetVertical : 0
        let minH = ceil(safeLine + safeInset)
        let maxH = ceil(safeLine * CGFloat(maxLines) + safeInset)
        if fast, utf8Count > fastByteThreshold {
            return Result(width: width, height: maxH, scrollEnabled: true)
        }
        let safeFit = fitHeight.isFinite && fitHeight > 0 ? fitHeight : minH
        let h = min(max(ceil(safeFit), minH), maxH)
        let scroll = safeFit > maxH + 1
        return Result(width: width, height: h, scrollEnabled: scroll)
    }

    /// The whole lines that fit in `height`, one at least: a page with little room never shows half a line.
    static func room(_ height: CGFloat, lineHeight: CGFloat, insetVertical: CGFloat) -> CGFloat {
        guard height.isFinite else { return .greatestFiniteMagnitude }
        let line = lineHeight.isFinite && lineHeight > 0 ? lineHeight : 20
        // (a point of grace: the height offered is often the one this gave, a rounding away)
        let lines = max(1, ((height + 1 - insetVertical) / line).rounded(.down))
        return ceil(line * lines + insetVertical)
    }
}
