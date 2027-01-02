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

// unfolded, on its side: sidebar and thread; the editor takes its own column
let land = DuoLayout(size: size(890, 580), top: 24, bottom: 22)
var f = land.frames(shown: land.size, sidebar: true, pane: false)
check(land.fold == .vertical, "landscape fold")
check(f[.sidebar]?.width == 200 && f[.main]?.minX == 200 && f[.main]?.maxX == 890, "landscape sidebar | thread", f)
f = land.frames(shown: land.size, sidebar: false, pane: true)
check(f[.main]?.maxX == 445 && f[.pane]?.minX == 445 && f[.pane]?.maxX == 890, "landscape halves meet on the fold", f)
f = land.frames(shown: land.size, sidebar: true, pane: true)
check(!land.overlays(pane: true) && f[.main]?.minX == 200 && f[.main]?.width == 329 && f[.pane]?.width == 361, "desktop columns", f)
check(f[.sidebar]?.maxX == f[.main]?.minX && f[.main]?.maxX == f[.pane]?.minX, "columns meet", f)
var book = land
book.division = CGRect(x: 434, y: 0, width: 22, height: 580)
book.halfFolded = true
f = book.frames(shown: book.size, sidebar: false, pane: true)
check(book.overlays(pane: true) && f[.rail]?.width == 52 && f[.main]?.minX == 52 && f[.main]?.maxX == 434 && f[.pane]?.minX == 456, "active book hinge", f)
f = book.frames(shown: book.size, sidebar: true, pane: false)
check(f[.sidebar]?.maxX == 434 && f[.main]?.minX == 456, "browse clear of book hinge", f)
var flat = book
flat.halfFolded = false
check(!flat.overlays(pane: true), "inactive hinge allows desktop")

// a bar docked at one side: the fold stays in the middle of the screen
let docked = DuoLayout(size: size(830, 600), leading: 60)
f = docked.frames(shown: docked.size, sidebar: false, pane: true)
check(f[.main]?.maxX == 385 && f[.pane]?.width == 445, "uneven safe area", f)

// upright: the viewer above the fold, the thread below it
let port = DuoLayout(size: size(626, 832), top: 24, bottom: 34)
f = port.frames(shown: port.size, sidebar: false, pane: true)
check(port.fold == .horizontal && f[.pane]?.maxY == 421 && f[.main]?.minY == 421 && f[.main]?.maxY == 832, "portrait halves", f)
f = port.frames(shown: port.size, sidebar: true, pane: false)
check(f[.sidebar]?.width == 232 && f[.main]?.width == 394, "portrait sidebar | thread", f)
f = port.frames(shown: port.size, sidebar: false, pane: false)
check(f[.rail]?.width == 52 && f[.main]?.width == 574, "portrait collapsed", f)
f = port.frames(shown: port.size, sidebar: true, pane: true)
check(port.overlays(pane: true) && f[.pane]?.minX == 52 && f[.sidebar]?.width == 300, "drawer leaves stack unchanged", f)
var dragged = port
dragged.split = 0.35
f = dragged.frames(shown: dragged.size, sidebar: false, pane: true)
check(f[.pane]?.height == 291 && f[.main]?.minY == f[.pane]?.maxY, "dragged divider", f)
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
table.split = 0.35
f = table.frames(shown: table.size, sidebar: false, pane: true)
check(f[.pane]?.maxY == 411 && f[.main]?.minY == 431, "tabletop clears the fold", f)
f = table.frames(shown: size(626, 530), sidebar: false, pane: true)
check(f[.pane]?.height == 0 && f[.main] == CGRect(x: 0, y: 0, width: 626, height: 411), "tabletop keyboard: the thread takes the upper half", f)
f = table.frames(shown: size(626, 400), sidebar: false, pane: true)
check(f[.main]?.height == 400, "tabletop, a tall keyboard: never past what is shown", f)
f = table.frames(shown: size(626, 600), sidebar: false, pane: true)
check(f[.pane]?.maxY == 411 && f[.main]?.height == 169, "tabletop, a low keyboard: both halves stay", f)

// Hardware wins over aspect ratio when the device reports a different direction.
var uprightBook = port
uprightBook.division = CGRect(x: 303, y: 0, width: 20, height: 832)
uprightBook.halfFolded = true
f = uprightBook.frames(shown: uprightBook.size, sidebar: false, pane: true)
check(!uprightBook.stacked && f[.main]?.maxX == 303 && f[.pane]?.minX == 323, "reported vertical hinge", f)

let tall = DuoLayout(size: size(669, 951)), wide = DuoLayout(size: size(951, 669))
check(tall.stacked && wide.wide && !wide.overlays(pane: true), "alternate inner dimensions")
for layout in [land, port, docked, book, table, uprightBook, dragged, tall, wide, DuoLayout(size: size(804, 580)), DuoLayout(size: size(803, 580))] {
    for sidebar in [false, true] {
        for pane in [false, true] {
            for h in [layout.size.height, 400, 160] {
                let shown = size(layout.size.width, h)
                let frames = layout.frames(shown: shown, sidebar: sidebar, pane: pane)
                for (part, r) in frames where !r.isEmpty {
                    check(CGRect(origin: .zero, size: shown).contains(r), "in bounds \(part)", frames)
                    if layout.halfFolded, let strip = layout.division {
                        check(strip.intersection(r).isEmpty, "clear of active strip \(part)", frames)
                    }
                    if part == .sidebar && layout.overlays(pane: pane) { continue }
                    for (other, rect) in frames where other != part && other != .sidebar && !rect.isEmpty {
                        check(r.intersection(rect).isEmpty, "separate \(part) and \(other)", frames)
                    }
                }
            }
        }
    }
}

// Both home candidates share navigation and give long titles room when there is no viewer.
for (original, normal, enlarged) in [(land, 320, 400), (port, 260, 266), (docked, 299, 382)] as [(DuoLayout, CGFloat, CGFloat)] {
    check(!original.showsBack(depth: 1), "baseline first selection")
    for large in [false, true] {
        var home = original
        home.homeOverview = true
        home.accessibilityText = large
        check(!home.showsBack(depth: 0) && home.showsBack(depth: 1) && home.showsBack(depth: 2), "overview back stack")
        let parts = home.frames(shown: home.size, sidebar: true, pane: false)
        check(parts[.sidebar]?.width == (large ? enlarged : normal), "home list width", parts)
        for sidebar in [true, false] {
            let before = original.frames(shown: original.size, sidebar: sidebar, pane: true)
            check(home.frames(shown: home.size, sidebar: sidebar, pane: true) == before, "unchanged viewer")
        }
    }
}
for width in stride(from: 580, through: 1194, by: 1) {
    for large in [false, true] {
        let home = DuoLayout(size: size(CGFloat(width), 626), homeOverview: true, accessibilityText: large)
        let parts = home.frames(shown: home.size, sidebar: true, pane: false)
        check((parts[.main]?.width ?? 0) >= 360 && (parts[.sidebar]?.width ?? 0) >= 220, "list and detail fit", parts)
        check(parts[.sidebar]?.maxX == parts[.main]?.minX && parts[.main]?.maxX == home.size.width, "no gap", parts)
    }
}
for original in [cover, book, table, uprightBook] {
    var home = original
    home.homeOverview = true
    check(home.frames(shown: home.size, sidebar: true, pane: false) == original.frames(shown: original.size, sidebar: true, pane: false), "cover and hinge unchanged")
}
check(cover.showsBack(depth: 1), "cover can pop first selection")

// a big tablet: three side by side
let pad = DuoLayout(size: size(1194, 790))
f = pad.frames(shown: pad.size, sidebar: true, pane: true)
check(!pad.overlays(pane: true) && f[.sidebar]?.maxX == 340 && f[.main]?.minX == 340 && f[.main]?.maxX == f[.pane]?.minX && f[.pane]?.maxX == 1194, "three columns", f)

// the strip with the clock and a bar's buttons: only where one side has it and height is short
check(DuoLayout(size: size(867, 370), trailing: 84, bottom: 299).landscape && !DuoLayout(size: size(466, 387), bottom: 291).landscape, "a keyboard does not turn the screen")

print("duo-layout: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
