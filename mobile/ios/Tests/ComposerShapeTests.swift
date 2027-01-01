import CoreGraphics
import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
typealias S = ComposerShape

// the widths it is used at: half an open Duo and a small phone; the cover beside its camera (382) and phones; a Duo on its side
for (w, room) in [(300, .narrow), (375, .narrow), (376, .medium), (382, .medium), (390, .medium), (466, .medium), (559, .medium), (560, .wide), (626, .wide), (867, .wide)] as [(CGFloat, S.Room)] {
    check(S.room(w) == room, "room \(w)", S.room(w))
}

// the keyboard up, or a short screen: one row at every width, and no trace of the meters
for room in [S.Room.narrow, .medium, .wide] {
    for (typing, dense) in [(true, false), (false, true), (true, true)] {
        let s = S(room: room, typing: typing, dense: dense)
        check(s.row && !s.meter, "one row, no meter: \(room) typing=\(typing) dense=\(dense)", s)
    }
}
// a tall phone at rest: the field over its buttons, both the mic and Send, the model by name
let rest = S(room: .narrow, typing: false, dense: false)
check(!rest.row && rest.model == .chip && rest.meter && !rest.swaps, "at rest", rest)
// an upright, open Duo at rest has the width for one row
let open = S(room: .wide, typing: false, dense: false)
check(open.row && open.model == .chip && open.meter && !open.swaps, "open Duo at rest", open)
// the model never goes missing: by name, by mark or in the menu
check(S(room: .narrow, typing: true, dense: false).model == .menu, "a small phone's model is in the menu while typing")
check(S(room: .medium, typing: false, dense: true).model == .mark, "the cover has the maker's mark")
check(S(room: .narrow, typing: true, dense: false).swaps && !S(room: .wide, typing: true, dense: true).swaps, "the mic gives Send its place only where it is narrow")
// a row is 44 pt with its padding, and no press area is smaller
check(S.item + 2 * S.pad == 44 && S.item + S.gap == 44, "44 pt")

let screen = CGRect(x: 0, y: 0, width: 951, height: 669)
check(S.typing(keyboard: CGRect(x: 0, y: 391, width: 951, height: 278), screen: screen), "keyboard up")
check(!S.typing(keyboard: CGRect(x: 0, y: 669, width: 951, height: 278), screen: screen), "keyboard gone below the screen")
check(!S.typing(keyboard: CGRect(x: 0, y: 600, width: 951, height: 278), screen: screen), "only a hardware keyboard's bar")
check(!S.typing(keyboard: .zero, screen: screen), "a keyboard faded away")

print("composer shape: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
