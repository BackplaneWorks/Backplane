// ComposerSizing (UIKitField width sanitization, height clamping, scroll-enable decision).
// Compiled with Backplane/ComposerSizing.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import CoreGraphics
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) {
    if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") }
}

// 1. Width sanitization: never collapse to 0, negative, NaN, or infinity during SwiftUI layout probes.
check(ComposerSizing.resolveWidth(proposed: 362, currentBoundsWidth: 0) == 362, "uses finite positive proposal", ComposerSizing.resolveWidth(proposed: 362, currentBoundsWidth: 0))
check(ComposerSizing.resolveWidth(proposed: nil, currentBoundsWidth: 362) == 362, "nil proposal falls back to current bounds", ComposerSizing.resolveWidth(proposed: nil, currentBoundsWidth: 362))
check(ComposerSizing.resolveWidth(proposed: 0, currentBoundsWidth: 362) == 362, "zero proposal probe keeps current bounds", ComposerSizing.resolveWidth(proposed: 0, currentBoundsWidth: 362))
check(ComposerSizing.resolveWidth(proposed: .infinity, currentBoundsWidth: 362) == 362, "infinite proposal probe keeps current bounds", ComposerSizing.resolveWidth(proposed: .infinity, currentBoundsWidth: 362))
check(ComposerSizing.resolveWidth(proposed: .nan, currentBoundsWidth: 362) == 362, "NaN proposal keeps current bounds", ComposerSizing.resolveWidth(proposed: .nan, currentBoundsWidth: 362))
check(ComposerSizing.resolveWidth(proposed: 0, currentBoundsWidth: 0) == ComposerSizing.defaultWidth, "zero proposal and zero bounds falls back to default", ComposerSizing.resolveWidth(proposed: 0, currentBoundsWidth: 0))

// 2. Height clamping and stability across 1..5 lines and 6+ scrolling lines.
let r1 = ComposerSizing.measure(width: 362, fitHeight: 20, lineHeight: 20.3, insetVertical: 4, utf8Count: 0, fast: true)
check(r1 == ComposerSizing.Result(width: 362, height: 25, scrollEnabled: false), "empty clamps to 1 line without scrolling", r1)

let r2 = ComposerSizing.measure(width: 362, fitHeight: 48, lineHeight: 20.3, insetVertical: 4, utf8Count: 47, fast: true)
check(r2 == ComposerSizing.Result(width: 362, height: 48, scrollEnabled: false), "2-line fit stays 48 without scrolling", r2)

// Repeated identical measurements must produce identical height and scrollEnabled (0 pt jitter).
let r2Again = ComposerSizing.measure(width: 362, fitHeight: 48, lineHeight: 20.3, insetVertical: 4, utf8Count: 47, fast: true)
check(r2 == r2Again, "repeated measurement is deterministic", r2Again)

// 5-line boundary: exactly maxH does not enable scrolling; > maxH + 1 enables scrolling.
let r5 = ComposerSizing.measure(width: 362, fitHeight: 106, lineHeight: 20.3, insetVertical: 4, utf8Count: 200, fast: true)
check(r5 == ComposerSizing.Result(width: 362, height: 106, scrollEnabled: false), "5-line fit at maxH does not scroll", r5)

let r6 = ComposerSizing.measure(width: 362, fitHeight: 128, lineHeight: 20.3, insetVertical: 4, utf8Count: 240, fast: true)
check(r6 == ComposerSizing.Result(width: 362, height: 106, scrollEnabled: true), "6-line fit clamps to maxH and enables scrolling", r6)

// Fast path (> 600 bytes) clamps immediately to maxH with scrolling enabled.
let rFast = ComposerSizing.measure(width: 362, fitHeight: 0, lineHeight: 20.3, insetVertical: 4, utf8Count: 601, fast: true)
check(rFast == ComposerSizing.Result(width: 362, height: 106, scrollEnabled: true), "fast path over 600 bytes clamps to maxH and scrolls", rFast)

// Fast path disabled still measures fitHeight.
let rSlow = ComposerSizing.measure(width: 362, fitHeight: 48, lineHeight: 20.3, insetVertical: 4, utf8Count: 601, fast: false)
check(rSlow == ComposerSizing.Result(width: 362, height: 48, scrollEnabled: false), "fast=false uses measured fitHeight", rSlow)

print("ComposerSizing: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
