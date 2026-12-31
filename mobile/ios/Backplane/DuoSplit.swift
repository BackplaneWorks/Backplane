import CoreGraphics

// How high the viewer stands over the thread on an upright, unfolded screen. It starts on the fold; its lower edge can be dragged and rests at one of
// three places. No UIKit and no SwiftUI here: Tests/DuoSplitTests.swift runs it alone.

enum DuoSplit {
    /// The low rest: enough of a board to follow along while reading.
    static let low: CGFloat = 0.35

    /// The viewer's height for a kept share of the container's height (nil: the fold). The thread keeps `mainMin`, whatever was asked.
    static func paneHeight(share: CGFloat?, crease: CGFloat, height: CGFloat, paneMin: CGFloat, mainMin: CGFloat) -> CGFloat {
        let most = max(height - mainMin, 0)
        let asked = share.map { ($0 * height).rounded() } ?? crease
        return min(max(asked, min(paneMin, most)), most)
    }

    /// Where a dragged edge comes to rest: the share to keep, nil on the fold. 1 is as high as the thread allows.
    static func snapped(edge: CGFloat, crease: CGFloat, height: CGFloat, paneMin: CGFloat, mainMin: CGFloat) -> CGFloat? {
        let rests: [CGFloat?] = [nil, low, 1]
        func away(_ s: CGFloat?) -> CGFloat { abs(paneHeight(share: s, crease: crease, height: height, paneMin: paneMin, mainMin: mainMin) - edge) }
        return rests.min { away($0) < away($1) } ?? nil
    }

    /// The next rest up or down, for VoiceOver's adjust gesture.
    static func stepped(_ share: CGFloat?, larger: Bool) -> CGFloat? {
        guard let s = share else { return larger ? 1 : low }
        if larger { return s < 0.5 ? nil : 1 }
        return s > 0.5 ? nil : low
    }
}

/// Which threads the slim rail shows, and in what order. A thread keeps its place while it stays among them: a row must not move under a finger.
enum DuoRailOrder {
    static func merged(_ shown: [String], ranked: [String], limit: Int) -> [String] {
        let now = Array(ranked.prefix(limit)), keep = Set(now)
        let kept = shown.filter { keep.contains($0) }, had = Set(kept)
        return kept + now.filter { !had.contains($0) }
    }

    /// Words that tell no title from another ("Fix the board" is FB).
    private static let small: Set<String> = ["a", "an", "the", "of", "to", "in", "on", "for", "and", "el", "la", "los", "las", "un", "una", "de", "del", "en", "y"]

    /// Two letters for a title: the first of its first two words that say something, or the first two of its only one.
    static func initials(_ title: String) -> String {
        let all = title.split { !$0.isLetter && !$0.isNumber }, telling = all.filter { !small.contains($0.lowercased()) }
        let words = telling.isEmpty ? all : telling
        guard let a = words.first else { return "#" }
        // a word of a script without spaces says enough with one character
        if let s = a.unicodeScalars.first, s.value >= 0x2E80 { return String(a.prefix(1)) }
        if words.count > 1, let b = words[1].first, let c = a.first { return (String(c) + String(b)).uppercased() }
        return String(a.prefix(2)).uppercased()
    }
}
