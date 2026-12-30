import CoreGraphics
import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
func size(_ w: CGFloat, _ h: CGFloat) -> CGSize { CGSize(width: w, height: h) }

// what is wide: both ways an unfolded Duo is held; not its cover, half of it, a slab phone, or a slab phone on its side
for (w, h, wide) in [(466, 678, false), (678, 466, false), (626, 890, true), (890, 626, true), (445, 626, false), (440, 956, false), (956, 440, false), (744, 1133, true)] as [(CGFloat, CGFloat, Bool)] {
    check(DuoLayout(size: size(w, h)).wide == wide, "wide \(w)x\(h)")
}

check(DuoLayout(size: size(890, 480), top: 24, bottom: 122).wide, "a download's strip does not fold the workspace")
check(!DuoLayout(size: size(956, 350), top: 0, bottom: 90).wide, "a slab phone on its side stays one column with its bars counted")

// compact: the thread is all there is, whatever was open
let cover = DuoLayout(size: size(466, 600))
check(cover.frames(shown: cover.size, sidebar: true, pane: true) == [.main: CGRect(x: 0, y: 0, width: 466, height: 600)], "cover is one column")

// unfolded, on its side: sidebar and thread; with the viewer both take a half and the sidebar slides over them
let land = DuoLayout(size: size(890, 580), top: 24, bottom: 22)
var f = land.frames(shown: land.size, sidebar: true, pane: false)
check(land.fold == .vertical, "landscape fold")
check(f[.sidebar]?.width == 320 && f[.main]?.minX == 320 && f[.main]?.maxX == 890, "landscape sidebar | thread", f)
f = land.frames(shown: land.size, sidebar: false, pane: true)
check(f[.main]?.maxX == 445 && f[.pane]?.minX == 445 && f[.pane]?.maxX == 890, "landscape halves meet on the fold", f)
f = land.frames(shown: land.size, sidebar: true, pane: true)
check(land.overlays(pane: true) && f[.main]?.minX == 0 && f[.sidebar]?.width == 320, "sidebar slides over two panes", f)

// a bar docked at one side: the fold stays in the middle of the screen
let docked = DuoLayout(size: size(830, 600), leading: 60)
f = docked.frames(shown: docked.size, sidebar: false, pane: true)
check(f[.main]?.maxX == 385 && f[.pane]?.width == 445, "uneven safe area", f)

// upright: the viewer above the fold, the thread below it
let port = DuoLayout(size: size(626, 832), top: 24, bottom: 34)
f = port.frames(shown: port.size, sidebar: false, pane: true)
check(port.fold == .horizontal && f[.pane]?.maxY == 421 && f[.main]?.minY == 421 && f[.main]?.maxY == 832, "portrait halves", f)
f = port.frames(shown: port.size, sidebar: true, pane: false)
check(f[.sidebar]?.width == 256 && f[.main]?.width == 370, "portrait sidebar | thread", f)
// the keyboard: the thread keeps enough to read and write in, and a sliver of a viewer is not shown
f = port.frames(shown: size(626, 530), sidebar: false, pane: true)
check(f[.pane]?.height == 230 && f[.main]?.height == 300, "keyboard squeezes the viewer", f)
f = port.frames(shown: size(626, 400), sidebar: false, pane: true)
check(f[.pane]?.height == 0 && f[.main]?.height == 400, "no sliver", f)

// half folded: nothing in the fold's strip, and the keyboard leaves the upper half alone
var table = port
table.division = CGRect(x: 0, y: 411, width: 626, height: 20)
f = table.frames(shown: table.size, sidebar: false, pane: true)
check(f[.pane]?.maxY == 421 && f[.main]?.minY == 421, "flat: no strip, the halves meet in the fold's middle", f)
table.halfFolded = true
f = table.frames(shown: table.size, sidebar: false, pane: true)
check(f[.pane]?.maxY == 411 && f[.main]?.minY == 431, "tabletop clears the fold", f)
f = table.frames(shown: size(626, 530), sidebar: false, pane: true)
check(f[.pane]?.height == 0 && f[.main] == CGRect(x: 0, y: 0, width: 626, height: 411), "tabletop keyboard: the thread takes the upper half", f)
f = table.frames(shown: size(626, 400), sidebar: false, pane: true)
check(f[.main]?.height == 400, "tabletop, a tall keyboard: never past what is shown", f)
f = table.frames(shown: size(626, 600), sidebar: false, pane: true)
check(f[.pane]?.maxY == 411 && f[.main]?.height == 169, "tabletop, a low keyboard: both halves stay", f)

// a big tablet: three side by side
let pad = DuoLayout(size: size(1194, 790))
f = pad.frames(shown: pad.size, sidebar: true, pane: true)
check(!pad.overlays(pane: true) && f[.sidebar]?.maxX == 340 && f[.main]?.minX == 340 && f[.main]?.maxX == f[.pane]?.minX && f[.pane]?.maxX == 1194, "three columns", f)

print("duo-layout: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
