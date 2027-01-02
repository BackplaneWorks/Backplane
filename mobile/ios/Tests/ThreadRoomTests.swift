import CoreGraphics
import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }

// a folded Duo over its keyboard, as reported: 374 pt, the work panel open, a field of a panel, five lines of draft
let cover = ThreadRoom(height: 374, head: 44, above: 100, below: 124, composer: 132, least: 44)
check(cover.chat >= ThreadRoom.chatFloor(374) - 0.01 && cover.above >= 43.9 && cover.below > cover.above, "the chat keeps its least, and the field over the box has more room than the work", cover)
check(cover.composer >= 76 && cover.composer < 132, "the draft gives way", cover)
// the same page with a line for the work and one line of draft: at least 60% of it is chat
let calm = ThreadRoom(height: 374, head: 36, above: 44, below: 0, composer: 45, least: 45)
check(calm.chat / 374 >= 0.6, "60% chat", calm.chat / 374)
check(calm.above == 44 && calm.composer == 45, "a page with room gives everyone all of it", calm)
// a long draft alone: its share and no more
let draft = ThreadRoom(height: 374, head: 36, above: 0, below: 0, composer: 300, least: 45)
check(abs(draft.composer - 374 * 0.36) < 0.01, "a draft has a limit", draft)

// whatever is open, on every page: nothing runs over, nothing is negative, the chat has its least wherever the head and one line leave it
for height in stride(from: CGFloat(120), through: 900, by: 26) {
    for head in [0, 36, 44, 92] as [CGFloat] { for above in [0, 44, 100, 400] as [CGFloat] { for below in [0, 60, 124, 500] as [CGFloat] {
        for (least, composer) in [(44, 44), (44, 132), (110, 200), (150, 330)] as [(CGFloat, CGFloat)] {
            let r = ThreadRoom(height: height, head: head, above: above, below: below, composer: composer, least: least)
            let at = "\(height) \(head) \(above) \(below) \(least)-\(composer)"
            check(r.head == head && r.composer >= least && r.composer <= composer, "the head and one line of draft: \(at)", r)
            check(min(r.above, r.chat, r.below) >= 0 && r.above <= above && r.below <= below, "no more than a panel needs: \(at)", r)
            if head + least <= height { check(r.head + r.above + r.chat + r.below + r.composer <= height + 0.01, "fits: \(at)", r) }
            let free = height - head - least
            check(r.chat >= min(ThreadRoom.chatFloor(height), max(0, free)) - 0.01, "some chat: \(at)", r)
        }
    } } }
}

print("thread room: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
