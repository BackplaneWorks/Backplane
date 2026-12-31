import CoreGraphics
import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

// an unfolded Duo held upright, its bars taken off
func pane(_ share: CGFloat?, _ height: CGFloat = 832) -> CGFloat { DuoSplit.paneHeight(share: share, crease: 421, height: height, paneMin: 160, mainMin: 300) }
func rest(_ edge: CGFloat) -> CGFloat? { DuoSplit.snapped(edge: edge, crease: 421, height: 832, paneMin: 160, mainMin: 300) }

check(pane(nil) == 421, "starts on the fold", pane(nil))
check(pane(0.35) == 291, "low", pane(0.35))
check(pane(1) == 532, "high leaves the thread its least", pane(1))
check(pane(0.05) == 160, "never a sliver", pane(0.05))
check(pane(nil, 530) == 230, "the keyboard squeezes the viewer", pane(nil, 530))
check(pane(nil, 400) == 100 && pane(1, 200) == 0, "no room: the thread first")

check(rest(430) == nil && rest(380) == nil, "near the fold rests on it")
check(rest(300) == 0.35 && rest(0) == 0.35, "low rest", rest(300) as Any)
check(rest(500) == 1 && rest(900) == 1, "high rest", rest(500) as Any)

check(DuoSplit.stepped(nil, larger: true) == 1 && DuoSplit.stepped(nil, larger: false) == 0.35, "steps from the fold")
check(DuoSplit.stepped(0.35, larger: true) == nil && DuoSplit.stepped(1, larger: false) == nil, "steps back to the fold")
check(DuoSplit.stepped(1, larger: true) == 1 && DuoSplit.stepped(0.35, larger: false) == 0.35, "steps end")

check(DuoRailOrder.merged([], ranked: ["a", "b", "c"], limit: 2) == ["a", "b"], "first fill")
check(DuoRailOrder.merged(["a", "b"], ranked: ["b", "a"], limit: 2) == ["a", "b"], "a new rank moves nothing")
check(DuoRailOrder.merged(["a", "b"], ranked: ["c", "b", "a"], limit: 2) == ["b", "c"], "one leaves, one comes last")

check(DuoRailOrder.initials("Fix the regulator") == "FR" && DuoRailOrder.initials("Route USB") == "RU", "two words that say something")
check(DuoRailOrder.initials("The") == "TH", "only a small word")
check(DuoRailOrder.initials("board") == "BO", "one word")
check(DuoRailOrder.initials("[wip] 3v3 rail") == "W3", "punctuation")
check(DuoRailOrder.initials("基板の配線") == "基", "no spaces")
check(DuoRailOrder.initials("  ") == "#", "nothing to say")

print("duo-split: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
