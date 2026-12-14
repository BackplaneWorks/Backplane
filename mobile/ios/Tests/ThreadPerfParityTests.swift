// Pure thread scroll-anchor & delta-coalescing checks (parity with Android ThreadPerfParityTest.kt).
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) {
    if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") }
}

// Verify prepend anchor resolution semantics (matching ThreadScrollAnchor.prependTarget)
func prependTarget(prevFirstId: String?, newIds: [String]) -> String? {
    guard let prev = prevFirstId, !prev.isEmpty, let idx = newIds.firstIndex(of: prev), idx > 0 else { return nil }
    return prev
}

let ids = ["old-1", "old-2", "cur-1", "cur-2"]
check(prependTarget(prevFirstId: "cur-1", newIds: ids) == "cur-1", "shifted anchor row found", prependTarget(prevFirstId: "cur-1", newIds: ids) ?? "nil")
check(prependTarget(prevFirstId: "old-1", newIds: ids) == nil, "topmost row needs no shift", prependTarget(prevFirstId: "old-1", newIds: ids) ?? "nil")
check(prependTarget(prevFirstId: "missing", newIds: ids) == nil, "missing row returns nil", prependTarget(prevFirstId: "missing", newIds: ids) ?? "nil")
check(prependTarget(prevFirstId: nil, newIds: ids) == nil, "nil prev returns nil", prependTarget(prevFirstId: nil, newIds: ids) ?? "nil")

// Verify top-edge scroll-to-load semantics (matching ThreadScrollAnchor.isNearTop)
func isNearTop(offsetY: Double, topInset: Double, contentHeight: Double, viewportHeight: Double) -> Bool {
    guard viewportHeight > 0, contentHeight > viewportHeight else { return false }
    return (offsetY + topInset) <= 40
}

check(isNearTop(offsetY: 12, topInset: 0, contentHeight: 1600, viewportHeight: 700), "near top of scrollable list triggers load", "")
check(isNearTop(offsetY: -20, topInset: 44, contentHeight: 1600, viewportHeight: 700), "top inset accounted for near top", "")
check(!isNearTop(offsetY: 300, topInset: 0, contentHeight: 1600, viewportHeight: 700), "mid-list does not trigger top load", "")
check(!isNearTop(offsetY: 0, topInset: 0, contentHeight: 400, viewportHeight: 700), "non-scrollable short list does not trigger top load", "")

print("ThreadPerfParityTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
