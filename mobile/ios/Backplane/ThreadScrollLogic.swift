import Foundation

/// Pure scroll-stick, anchor-preservation, and directional swipe-gesture decisions for iOS conversation feeds.
/// Kept free of SwiftUI/UIKit so unit tests can verify every edge case directly via `swiftc`.
enum ThreadScrollLogic {
    /// Tighter detach threshold while the user is actively dragging up (prevents 33-50ms streaming chunks from
    /// snapping them back before they travel 80pt).
    static let userDetachThreshold: Double = 18
    /// Re-attach threshold when the user scrolls back down near the bottom.
    static let reattachThreshold: Double = 24
    /// Generous threshold when idle (content growth burst before auto-scroll catches up).
    static let passiveStayThreshold: Double = 80

    /// Determines whether the reader is still pinned to the bottom of the scroll view.
    /// Uses content-coordinate `visibleMaxY` (which already accounts for top/bottom safe-area and keyboard insets).
    static func isAtEnd(
        contentHeight: Double,
        visibleMaxY: Double,
        visibleHeight: Double,
        previouslyAtEnd: Bool,
        userScrolling: Bool
    ) -> Bool {
        if contentHeight <= visibleHeight + 1 { return true }
        let distanceFromBottom = max(0, contentHeight - visibleMaxY)
        if previouslyAtEnd {
            let limit = userScrolling ? userDetachThreshold : passiveStayThreshold
            return distanceFromBottom <= limit
        } else {
            return distanceFromBottom <= reattachThreshold
        }
    }

    /// Whether programmatic auto-scroll to the bottom is allowed right now.
    /// Never fights an active user touch, drag, or momentum deceleration.
    static func shouldAutoScrollToBottom(
        atEnd: Bool,
        userScrolling: Bool,
        restoringAnchor: Bool,
        hasPendingAsk: Bool = false
    ) -> Bool {
        atEnd && !userScrolling && !restoringAnchor && !hasPendingAsk
    }

    /// Whether a `list.count` change should re-pin a saved `anchorEntryId`.
    /// Only allowed during initial mid-scroll restore or the one-shot 10->40 initial window expansion,
    /// and never once the user has started scrolling (appending at the bottom must never snap back to an old anchor).
    static func shouldPinRestoredAnchor(
        atEnd: Bool,
        anchorEntryId: String?,
        restoringAnchor: Bool,
        expandingInitialWindow: Bool,
        userHasScrolled: Bool,
        containsAnchor: Bool
    ) -> Bool {
        guard !atEnd, !userHasScrolled, let target = anchorEntryId, !target.isEmpty, containsAnchor else {
            return false
        }
        return restoringAnchor || expandingInitialWindow
    }

    /// Estimates the topmost visible entry ID from scroll geometry once scrolling settles to `.idle`,
    /// avoiding per-row `.onAppear` inside a non-lazy `VStack` (which only fires on insertion).
    static func estimateAnchorEntryId(
        visibleMinY: Double,
        contentHeight: Double,
        entryIds: [String]
    ) -> String? {
        guard !entryIds.isEmpty else { return nil }
        guard contentHeight > 1 else { return entryIds.first }
        let fraction = min(1.0, max(0.0, visibleMinY / contentHeight))
        let idx = min(entryIds.count - 1, max(0, Int((fraction * Double(entryIds.count)).rounded(.down))))
        return entryIds[idx]
    }

    /// Directional velocity gate for UIKit `UIPanGestureRecognizer` swipe-to-reply.
    /// Rejects vertical and diagonal scrolls immediately before the gesture begins so `UIScrollView`
    /// never competes with or stalls behind reply swipe recognition.
    static func shouldBeginReplySwipe(
        velocityX: Double,
        velocityY: Double,
        hasReplyRef: Bool
    ) -> Bool {
        guard hasReplyRef else { return false }
        return velocityX > 0 && abs(velocityX) > abs(velocityY) * 2.0
    }

    /// Leave room to cross the trigger on short pages, even when opening at the bottom.
    static let topLoadThreshold: Double = 40

    /// Whether the viewport is near the top of a conversation taller than the viewport (#2427).
    static func isNearTop(offsetY: Double, topInset: Double, contentHeight: Double, viewportHeight: Double) -> Bool {
        guard viewportHeight > 0, contentHeight > viewportHeight else { return false }
        let runway = min(viewportHeight, (contentHeight - viewportHeight) * 0.5)
        return (offsetY + topInset) <= max(topLoadThreshold, runway)
    }

    /// Whether arriving near the top should fetch one earlier page: only a reader who scrolled there by hand, with older history left (#2427).
    static func shouldLoadOlderAtTop(userHasScrolled: Bool, atEnd: Bool, restoringAnchor: Bool, hasOlder: Bool) -> Bool {
        userHasScrolled && !atEnd && !restoringAnchor && hasOlder
    }

    /// Maximum automatic older-page fetches on thread open to fill an under-full viewport (#2425).
    static let maxInitialFillPages = 5

    /// Whether an open thread should automatically fetch an earlier page because folded/short entries
    /// leave the viewport under-filled while older history is still available (#2425).
    static func shouldAutoFillViewport(
        contentHeight: Double, viewportHeight: Double,
        hasOlder: Bool, loaded: Bool, fullWindowReady: Bool, pagesFetched: Int
    ) -> Bool {
        guard hasOlder, loaded, fullWindowReady, pagesFetched < maxInitialFillPages else { return false }
        guard viewportHeight > 0, contentHeight > 0 else { return false }
        return contentHeight < viewportHeight
    }
}
