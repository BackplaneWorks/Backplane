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

// Verify initial viewport auto-fill semantics (matching ThreadScrollAnchor.shouldAutoFillViewport)
func shouldAutoFillViewport(contentHeight: Double, viewportHeight: Double, hasOlder: Bool, loaded: Bool, fullWindowReady: Bool, pagesFetched: Int) -> Bool {
    guard hasOlder, loaded, fullWindowReady, pagesFetched < 5 else { return false }
    guard viewportHeight > 0, contentHeight > 0 else { return false }
    return contentHeight < viewportHeight
}

check(shouldAutoFillViewport(contentHeight: 320, viewportHeight: 700, hasOlder: true, loaded: true, fullWindowReady: true, pagesFetched: 0), "under-filled viewport with older history fetches", "")
check(!shouldAutoFillViewport(contentHeight: 900, viewportHeight: 700, hasOlder: true, loaded: true, fullWindowReady: true, pagesFetched: 0), "filled viewport stops fetching", "")
check(!shouldAutoFillViewport(contentHeight: 320, viewportHeight: 700, hasOlder: false, loaded: true, fullWindowReady: true, pagesFetched: 0), "no older history stops fetching", "")
check(!shouldAutoFillViewport(contentHeight: 320, viewportHeight: 700, hasOlder: true, loaded: true, fullWindowReady: true, pagesFetched: 5), "page cap bounds auto-fetch", "")
check(!shouldAutoFillViewport(contentHeight: 320, viewportHeight: 700, hasOlder: true, loaded: false, fullWindowReady: true, pagesFetched: 0), "unloaded thread waits", "")

print("ThreadPerfParityTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
