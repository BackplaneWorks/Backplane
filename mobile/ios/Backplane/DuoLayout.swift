import CoreGraphics

// Where the workspace's three parts go on a screen that folds: the sidebar, the open thread and the viewer. Only the container's size and the fold
// decide, never the device's name, so a cover display, an unfolded one, half of a split and a tablet all follow the same rules.
// No UIKit and no SwiftUI here: Tests/DuoLayoutTests.swift runs it alone.

/// The way the fold runs across the screen as it is held: down it (two halves side by side) or across it (one half above the other).
enum DuoFold: Equatable { case vertical, horizontal }
enum DuoPart: Hashable { case sidebar, main, pane }

struct DuoLayout: Equatable {
    /// The container, safe areas left out, the keyboard not counted.
    var size: CGSize = .zero
    /// The safe area before the container's origin. A bar docked at one side makes it uneven, and the fold is in the middle of the screen, not of what is left.
    var leading: CGFloat = 0, trailing: CGFloat = 0, top: CGFloat = 0, bottom: CGFloat = 0
    /// The fold as the system gives it, in the container's coordinates; none on a flat screen or an SDK that does not say.
    var division: CGRect?
    /// Half folded: the parts keep to their own half, with the fold's strip left free between them.
    var halfFolded = false

    /// Two columns fit: a 626 pt unfolded portrait and up. A phone on its side is wide too but too short for them.
    static let wideWidth: CGFloat = 580, wideHeight: CGFloat = 500
    /// From here all three stand side by side.
    static let threeWidth: CGFloat = 1100
    static let paneMin: CGFloat = 160, mainMin: CGFloat = 300
    /// The least a half can be and still hold a title bar and the composer.
    static let halfMin: CGFloat = 160

    /// By the screen's height, not what the bars leave of it: a download's strip or a link's note coming up must not fold the workspace.
    var wide: Bool { size.width >= Self.wideWidth && size.height + top + bottom >= Self.wideHeight }
    var fold: DuoFold {
        if let d = division, d.width != d.height { return d.width > d.height ? .horizontal : .vertical }
        return size.width + leading + trailing >= size.height + top + bottom ? .vertical : .horizontal
    }
    /// The fold along the axis it cuts, where it starts and ends: a strip to keep free while half folded, a line while flat.
    var crease: (from: CGFloat, to: CGFloat) {
        if let d = division {
            let (from, to) = fold == .vertical ? (d.minX, d.maxX) : (d.minY, d.maxY)
            return halfFolded ? (from, to) : ((from + to) / 2, (from + to) / 2)
        }
        let mid = fold == .vertical ? (size.width + leading + trailing) / 2 - leading : (size.height + top + bottom) / 2 - top
        return (mid, mid)
    }
    var sidebarWidth: CGFloat { min(max((size.width * 0.36).rounded(), 256), 340) }

    /// The sidebar slides over the others instead of taking width from them: there is no room for three.
    func overlays(pane: Bool) -> Bool { wide && pane && size.width < Self.threeWidth }

    /// The parts' places in `shown`, the container less the keyboard. A part without a place is not on screen.
    func frames(shown: CGSize, sidebar: Bool, pane: Bool) -> [DuoPart: CGRect] {
        guard wide else { return [.main: CGRect(origin: .zero, size: shown)] }
        var out: [DuoPart: CGRect] = [:]
        let over = overlays(pane: pane)
        let left = sidebar && !over ? sidebarWidth : 0
        if sidebar { out[.sidebar] = CGRect(x: 0, y: 0, width: over ? max(sidebarWidth, 300) : sidebarWidth, height: shown.height) }
        guard pane else {
            out[.main] = CGRect(x: left, y: 0, width: shown.width - left, height: shown.height)
            return out
        }
        let c = crease
        if fold == .horizontal, left == 0 {
            // the viewer above the fold, the thread and its composer below it, under the thumbs
            var from = c.from, to = c.to
            // half folded with the keyboard on the lower half: nothing fits under the fold, so the thread has the upper half until the keyboard goes
            if halfFolded, shown.height - to < Self.halfMin {
                out[.pane] = CGRect(x: 0, y: 0, width: shown.width, height: 0)
                out[.main] = CGRect(x: 0, y: 0, width: shown.width, height: min(from, shown.height))
                return out
            }
            // flat, the viewer gives the thread its height back
            if !halfFolded, shown.height - to < Self.mainMin { from = shown.height - Self.mainMin; to = from }
            if from < Self.paneMin { from = 0; to = 0 }
            out[.pane] = CGRect(x: 0, y: 0, width: shown.width, height: from)
            out[.main] = CGRect(x: 0, y: to, width: shown.width, height: max(shown.height - to, 0))
        } else {
            // side by side: the edge between them is the fold, or the middle of what the sidebar leaves
            let mid = left + (shown.width - left) / 2
            let from = left == 0 ? c.from : mid, to = left == 0 ? c.to : mid
            out[.main] = CGRect(x: left, y: 0, width: from - left, height: shown.height)
            out[.pane] = CGRect(x: to, y: 0, width: shown.width - to, height: shown.height)
        }
        return out
    }
}
