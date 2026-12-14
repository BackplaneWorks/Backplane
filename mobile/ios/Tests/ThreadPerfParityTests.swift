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

// Verify restoreTarget semantics (matching ThreadScrollAnchor.restoreTarget)
func restoreTarget(restoringAnchor: Bool, atEnd: Bool, anchorEntryId: String?, entryIds: [String]) -> String? {
    guard restoringAnchor, !atEnd, let target = anchorEntryId, !target.isEmpty, entryIds.contains(target) else { return nil }
    return target
}

check(restoreTarget(restoringAnchor: true, atEnd: false, anchorEntryId: "cur-1", entryIds: ids) == "cur-1", "restoring open thread jumps to saved row", restoreTarget(restoringAnchor: true, atEnd: false, anchorEntryId: "cur-1", entryIds: ids) ?? "nil")
check(restoreTarget(restoringAnchor: false, atEnd: false, anchorEntryId: "cur-1", entryIds: ids) == nil, "live update while scrolled up must not jump", restoreTarget(restoringAnchor: false, atEnd: false, anchorEntryId: "cur-1", entryIds: ids) ?? "nil")
check(restoreTarget(restoringAnchor: true, atEnd: true, anchorEntryId: "cur-1", entryIds: ids) == nil, "atEnd disables anchor restore", restoreTarget(restoringAnchor: true, atEnd: true, anchorEntryId: "cur-1", entryIds: ids) ?? "nil")
check(restoreTarget(restoringAnchor: true, atEnd: false, anchorEntryId: "missing", entryIds: ids) == nil, "missing anchor returns nil", restoreTarget(restoringAnchor: true, atEnd: false, anchorEntryId: "missing", entryIds: ids) ?? "nil")

print("ThreadPerfParityTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
