import Foundation

typealias S = ComposerSizing
func draft(_ fit: CGFloat, line: CGFloat = 20, bytes: Int = 32, mode: S.Mode = .compact,
           available: CGFloat? = nil, fast: Bool = true) -> S.Result {
    S.measure(width: 218, fitHeight: fit, lineHeight: line, insetVertical: 4,
              utf8Count: bytes, fast: fast, mode: mode, proposedHeight: available)
}

precondition(S.resolveWidth(proposed: .infinity, currentBoundsWidth: 218) == 218)
precondition(S.resolveWidth(proposed: 0, currentBoundsWidth: 0) == S.defaultWidth)
precondition(draft(0).height == 24 && !draft(24).scrollEnabled)
precondition(draft(44).height == 44 && !draft(44).scrollEnabled)
precondition(draft(64).height == 44 && draft(64).scrollEnabled)
precondition(draft(100, line: 47.5).height == 52)
precondition(draft(0, bytes: 601).height == 44 && draft(0, bytes: 601).scrollEnabled)
precondition(draft(24, bytes: 600).height == 24)
precondition(draft(24, bytes: 601, fast: false).height == 24)
precondition(draft(150, mode: .regular).height == 104)
precondition(draft(24, mode: .expanded, available: 300).height == 300)
precondition(draft(0, bytes: 8000, mode: .expanded, available: 170).scrollEnabled)
precondition(draft(24, mode: .expanded, available: .infinity).height == 104)
// The page probes for one line, then proposes its share of the remaining room.
precondition(draft(100, available: 0).height == 24)
precondition(draft(100, available: 40).height == 24)
precondition(draft(100, available: 40).scrollEnabled)
precondition(draft(0, bytes: 700, available: 40).height == 24)
precondition(draft(100, mode: .regular, available: 80).height == 64)
precondition(draft(100, line: 20.25, available: 45).height == 45)
precondition(draft(100, available: .infinity).height == 44)
print("ComposerSizing passed")
