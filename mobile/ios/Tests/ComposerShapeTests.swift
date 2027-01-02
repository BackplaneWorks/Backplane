import CoreGraphics
import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
typealias S = ComposerShape

// the widths it is used at: half an open Duo and a small phone; the cover beside its camera (382) and phones; a Duo on its side
for (w, room) in [(300, .narrow), (339, .narrow), (375, .medium), (382, .medium), (390, .medium), (466, .medium), (559, .medium), (560, .wide), (626, .wide), (867, .wide)] as [(CGFloat, S.Room)] {
    check(S.room(w) == room, "room \(w)", S.room(w))
}

// the model is in reach wherever there is room for it: by name, by mark, and while typing in half a Duo in the menu
for (room, rest, typing) in [(.narrow, .mark, .menu), (.medium, .mark, .mark), (.wide, .chip, .chip)] as [(S.Room, S.Model, S.Model)] {
    check(S(room: room, typing: false).model == rest && S(room: room, typing: true).model == typing, "the model: \(room)")
}
// Stop beside Send while typing: the mark gives it its place, and comes back with the turn's end or the keyboard's
check(S(room: .medium, typing: true, running: true).model == .menu && S(room: .medium, typing: false, running: true).model == .mark, "the model while a turn runs")
check(S(room: .wide, typing: true, running: true).model == .chip, "a wide row has room for both")
check(S(room: .medium, typing: false).swaps && !S(room: .wide, typing: true).swaps, "the mic gives Send its place only where it is narrow")
// a row is 44 pt with its padding, and no press area is smaller
// keyboard up on the cover: a 44 pt head, the line and the composer leave the conversation over 60% of the 374 pt over the keyboard
check((374 - 44 - S.line - S.item - 2 * S.pad) / 374 > 0.6, "the cover's conversation")
check(S.item + 2 * S.pad == 44 && S.item + S.gap == 44, "44 pt")

let screen = CGRect(x: 0, y: 0, width: 951, height: 669)
check(S.typing(keyboard: CGRect(x: 0, y: 391, width: 951, height: 278), screen: screen), "keyboard up")
check(!S.typing(keyboard: CGRect(x: 0, y: 669, width: 951, height: 278), screen: screen), "keyboard gone below the screen")
check(!S.typing(keyboard: CGRect(x: 0, y: 600, width: 951, height: 278), screen: screen), "only a hardware keyboard's bar")
check(!S.typing(keyboard: .zero, screen: screen), "a keyboard faded away")

print("composer shape: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
