import Foundation

/// The lists the person folded or unfolded on this phone, as the hub names them (`data.sections.open`).
enum OpenLists {
    /// Needs you has no head to unfold it on the home, and the hub sends a folded list as a count without its rows. So it is never folded,
    /// also not on a phone where an older app had folded it.
    static let never: Set<String> = ["sec:needs.shut"]
    static func kept(_ stored: [String]) -> Set<String> { Set(stored).subtracting(never) }
    static func pressed(_ toggle: String, in open: Set<String>) -> Set<String> {
        if never.contains(toggle) { return open.subtracting(never) }
        return open.symmetricDifference([toggle])
    }
}
