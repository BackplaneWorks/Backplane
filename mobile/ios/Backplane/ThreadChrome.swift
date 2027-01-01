import Foundation

/// Only a side bar leaves the title free to shrink. System navigation and the
/// dense back button both need their full hit area, even while reading history.
struct ThreadChrome {
    let singleLine: Bool
    let titleHeight: CGFloat

    init(side: Bool, typing: Bool, readingHistory: Bool, accessibility: Bool,
         hasProject: Bool, needsStatus: Bool) {
        singleLine = side && (typing || readingHistory) && !accessibility && !needsStatus
        titleHeight = singleLine && !hasProject ? 30 : 44
    }

    static func floatingLatest(accessibility: Bool, typing: Bool) -> Bool {
        // At large sizes the unread count can span the viewport. Give it
        // its own row so it cannot cover controls in the transcript.
        !accessibility || typing
    }
}
