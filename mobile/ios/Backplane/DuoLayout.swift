import CoreGraphics

// Where the workspace's three parts go on a screen that folds: the sidebar, the open thread and the viewer. Only the container's size and the fold
// decide, never the device's name, so a cover display, an unfolded one, half of a split and a tablet all follow the same rules.
// No UIKit and no SwiftUI here: Tests/DuoLayoutTests.swift runs it with DuoSplit.swift.

/// The way the fold runs across the screen as it is held: down it (two halves side by side) or across it (one half above the other).
enum DuoFold: Equatable { case vertical, horizontal }
enum DuoPart: Hashable { case sidebar, main, pane, rail }

struct DuoLayout: Equatable {
    /// The container, safe areas left out, the keyboard not counted.
    var size: CGSize = .zero
    /// The safe area before the container's origin. A bar docked at one side makes it uneven, and the fold is in the middle of the screen, not of what is left.
    var leading: CGFloat = 0, trailing: CGFloat = 0, top: CGFloat = 0, bottom: CGFloat = 0
    /// The fold as the system gives it, in the container's coordinates; none on a flat screen or an SDK that does not say.
    var division: CGRect?
    /// Half folded: the parts keep to their own half, with the fold's strip left free between them.
    var halfFolded = false

    var split: CGFloat?
    var homeOverview = false
    var accessibilityText = false

    /// Keep the home overview reachable from every page, including the first sidebar selection.
    func showsBack(depth: Int) -> Bool { !wide || depth > 1 || (homeOverview && depth == 1) }

    /// Two columns fit: a 626 pt unfolded portrait and up. A phone on its side is wide too but too short for them.
    static let wideWidth: CGFloat = 580, wideHeight: CGFloat = 500
    /// 184 for navigation, 300 for the thread and 320 for the editor.
    static let threeWidth: CGFloat = 804, railWidth: CGFloat = 52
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
    // A flat screen can span an inactive crease. Only a live division forces the two halves.
    var stacked: Bool { halfFolded ? fold == .horizontal : size.width + leading + trailing < size.height + top + bottom && size.width < Self.threeWidth }
    private func sidebarWidth(pane: Bool) -> CGFloat {
        // With no editor, spend the extra width on readable thread titles. Keep at
        // least a compact phone's width for the detail, even with larger text.
        if homeOverview && !pane {
            let target = accessibilityText ? min(400, (size.width * 0.46).rounded()) : min(340, max(260, (size.width * 0.36).rounded()))
            return min(size.width - 360, target)
        }
        if stacked { return min(340, max(232, (size.width * 0.36).rounded())) }
        if size.width < Self.threeWidth { return 256 }
        if size.width >= 1100 { return 340 }
        return min(size.width - Self.mainMin - 320, max(184, (size.width * 0.225).rounded()))
    }
    /// Held on its side: height is what is short.
    var landscape: Bool { size.width + leading + trailing > size.height + top + bottom }
    func overlays(pane: Bool) -> Bool { wide && pane && (halfFolded || stacked || size.width < Self.threeWidth) }
    func railShown(sidebar: Bool, pane: Bool) -> Bool {
        guard wide else { return false }
        if halfFolded { return fold == .vertical && pane && crease.from >= Self.mainMin + Self.railWidth }
        return overlays(pane: pane) || !sidebar
    }

    func frames(shown: CGSize, sidebar: Bool, pane: Bool) -> [DuoPart: CGRect] {
        let w = shown.width, h = shown.height
        let full = CGRect(origin: .zero, size: shown)
        guard wide else { return [.main: full] }
        var out: [DuoPart: CGRect] = [:]
        let over = overlays(pane: pane)
        let rail = railShown(sidebar: sidebar, pane: pane)
        let sidebarWidth = sidebarWidth(pane: pane)
        let left = min(w, rail ? Self.railWidth : sidebar && !over ? sidebarWidth : 0)
        if rail { out[.rail] = CGRect(x: 0, y: 0, width: left, height: h) }
        if sidebar { out[.sidebar] = CGRect(x: 0, y: 0, width: over ? min(w, max(300, sidebarWidth)) : left, height: h) }

        if halfFolded {
            // An active hinge is a physical exclusion even when only browsing.
            let c = crease
            if fold == .vertical {
                let end = min(w, max(0, c.from)), start = min(w, max(end, c.to))
                let first = CGRect(x: 0, y: 0, width: end, height: h)
                let last = CGRect(x: start, y: 0, width: w - start, height: h)
                if sidebar { out[.sidebar] = first }
                let offset = rail ? min(left, end) : 0
                out[.main] = pane ? CGRect(x: offset, y: 0, width: end - offset, height: h) : last
                if pane { out[.pane] = last }
            } else {
                let end = min(h, max(0, c.from)), start = min(h, max(end, c.to))
                let first = CGRect(x: 0, y: 0, width: w, height: end)
                let bottomFits = h - start >= Self.halfMin
                if !bottomFits && sidebar && !pane {
                    out[.sidebar] = CGRect(x: 0, y: 0, width: left, height: end)
                    out[.main] = CGRect(x: left, y: 0, width: w - left, height: end)
                } else {
                    if sidebar { out[.sidebar] = first }
                    out[.main] = bottomFits ? CGRect(x: 0, y: start, width: w, height: h - start) : first
                }
                if pane { out[.pane] = bottomFits ? first : .zero }
            }
            return out
        }

        var main = CGRect(x: left, y: 0, width: w - left, height: h)
        if pane {
            if stacked {
                let center = fold == .horizontal ? crease.from : (size.height + bottom - top) / 2
                let edge = h < Self.paneMin + Self.mainMin ? 0 : DuoSplit.paneHeight(share: split, crease: center, height: h, paneMin: Self.paneMin, mainMin: Self.mainMin)
                out[.pane] = CGRect(x: left, y: 0, width: w - left, height: edge)
                main = CGRect(x: left, y: edge, width: w - left, height: h - edge)
            } else {
                // GPUI viewer::fit gives the editor 11/21 of the remaining width.
                let target = rail && fold == .vertical ? crease.from : left + ((w - left) * 10 / 21).rounded()
                let remaining = w - left
                let edge = remaining < Self.mainMin + 320 ? left + remaining / 2 : min(max(left + Self.mainMin, target), w - 320)
                main.size.width = edge - left
                out[.pane] = CGRect(x: edge, y: 0, width: w - edge, height: h)
            }
        }
        out[.main] = main
        return out
    }
}
