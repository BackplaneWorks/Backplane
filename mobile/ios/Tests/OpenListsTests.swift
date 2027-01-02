import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

let old = OpenLists.kept(["sec:needs.shut", "sec:running.shut", "sec:all"])
check(old == ["sec:running.shut", "sec:all"], "Needs you opens again after an update, the other lists stay as they were", old)
check(OpenLists.kept([]).isEmpty, "nothing stored")
check(OpenLists.pressed("sec:needs.shut", in: old) == old, "Needs you cannot be folded")
let once = OpenLists.pressed("sec:chats.shut", in: old)
check(once == old.union(["sec:chats.shut"]), "a press folds", once)
check(OpenLists.pressed("sec:chats.shut", in: once) == old, "a second press unfolds")

print("open lists: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
