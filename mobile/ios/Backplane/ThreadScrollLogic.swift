import CoreGraphics
import Foundation

/// Pure scroll-stick, anchor-preservation, and directional swipe-gesture decisions for iOS conversation feeds.
/// Kept free of SwiftUI/UIKit so unit tests can verify every edge case directly via `swiftc`.
enum ThreadScrollLogic {
    static func unread<Row: Identifiable>(_ prior: Int, old: String?, rows: [Row], atEnd: Bool) -> Int where Row.ID == String {
        guard !atEnd, !rows.isEmpty else { return 0 }
        guard let old, let index = rows.lastIndex(where: { $0.id == old }) else { return prior }
        return prior + rows.count - index - 1
    }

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

    /// The offset a list may have at most: its last row on the bottom edge (a list that does not fill the screen: its top).
    static func maxOffset(contentHeight: Double, viewportHeight: Double, topInset: Double, bottomInset: Double) -> Double {
        max(-topInset, contentHeight + bottomInset - viewportHeight)
    }

    /// Latest is an explicit request. Only the measured position after the move
    /// can confirm it. A list awaiting layout needs another chance at rest.
    static func jumpToLatest(
        contentHeight: Double, viewportHeight: Double, topInset: Double, bottomInset: Double,
        move: (Double) -> Double
    ) -> Bool? {
        guard viewportHeight > 0, contentHeight > 0 else { return nil }
        let end = maxOffset(contentHeight: contentHeight, viewportHeight: viewportHeight, topInset: topInset, bottomInset: bottomInset)
        return abs(move(end) - end) <= 1
    }

    /// Tracks an explicit tap on Latest until the scroll view is at rest and its offset is confirmed.
    struct LatestJump: Equatable {
        private(set) var pending = false

        private var newTouch = false

        mutating func begin() { pending = true; newTouch = false }

        // A quick flick may have ended before SwiftUI reports its phases.
        // Only touchesBegan counts, never the cancelled drag's touchesEnded.
        mutating func touchBegan() { if pending { newTouch = true } }
        func ignoreDragPhase(dragging: Bool) -> Bool { pending && !newTouch && !dragging }

        /// An explicit tap takes the list even from a drag still in progress.
        /// Stop first, then measure and move in the same event. Keep pending
        /// until layout (including removal of the dock) has settled.
        static func interrupt(touching: Bool, cancelPan: () -> Void, stop: () -> Void, move: () -> Bool?) -> Bool {
            if touching { cancelPan() }
            stop()
            return move() == true
        }

        /// Cancel a pending Latest request (new drag, fingerless upward scroll, fold/find/ask navigation, disappear, or detached settle).
        mutating func cancel() { pending = false }

        /// While a Latest request is pending, suppress passive `atEnd`/anchor updates so only confirmed settlement publishes arrival.
        var blocksPassiveUpdates: Bool { pending }
        /// Streaming `wantEnd()` must not cancel and postpone the settle check scheduled by a Latest tap.
        var allowsWantReschedule: Bool { !pending }
        /// An in-flight older page landing while Latest is pending must not capture and restore the old mid-list offset.
        var allowsPrependCapture: Bool { !pending }
        /// Residual fling samples (`taken()`) must not cancel a pending Latest tap.
        var allowsTakenCancel: Bool { !pending }

        /// Whether an upward movement observed at rest should cancel a pending Latest request.
        /// Residual fling samples (`decelerating` or first sample after tap with `from == nil`) and recent
        /// layout/keyboard room changes (`roomFor <= 0.5`) do not cancel it; a new status-bar/VoiceOver/keyboard
        /// scroll (`scrolledForThem`, `fingerless` upward move, or a legacy iOS 17.0–17.3 upward move in a steady room) does.
        func shouldCancelOnRestMove(
            _ now: Place, from: Place?, decelerating: Bool, scrolledForThem: Bool, fingerless: Bool, roomFor: Double
        ) -> Bool {
            guard pending else { return false }
            if scrolledForThem { return true }
            guard !decelerating, ThreadScrollLogic.movedUp(now, from: from) else { return false }
            return fingerless || roomFor > 0.5
        }

        enum Outcome: Equatable {
            /// Still waiting for layout or for the scroll view to come to rest.
            case waiting
            /// Confirmed at the bottom.
            case arrived
            /// At rest, but the scroll view did not reach the bottom; keep Latest visible and refresh the anchor.
            case failed
        }

        /// Resolve a pending Latest request once the scroll view is at rest.
        /// Returns `nil` when no Latest request is pending.
        mutating func resolve(
            canSettle: Bool,
            contentHeight: Double, viewportHeight: Double, topInset: Double, bottomInset: Double,
            move: (Double) -> Double
        ) -> Outcome? {
            guard pending else { return nil }
            guard canSettle else { return .waiting }
            guard let ok = ThreadScrollLogic.jumpToLatest(
                contentHeight: contentHeight, viewportHeight: viewportHeight,
                topInset: topInset, bottomInset: bottomInset, move: move
            ) else { return .waiting }
            pending = false
            return ok ? .arrived : .failed
        }
    }

    /// A list that nothing has moved for a moment, with no finger on it: where it goes, if it has to, and whether its reader is at its end.
    ///
    /// Until then nothing is concluded. While bars, the composer, the keyboard and rows are laid out, the list is short of its end for a frame or more,
    /// and taking that for the reader leaving it left a thread opened with the keyboard coming up stuck far above its newest message.
    ///
    /// Past its end it goes back, whoever put it there: `isAtEnd` takes such a list to be at its end, so nothing else would, and the last message
    /// stays at the top edge over an empty screen. `wanted`: the end is where it was going (a message came in, the room changed, the thread opened) for a
    /// reader who was there. Short of it for any other reason (a run was opened, a message was gone to) it stays, and `atEnd` says where that is.
    static func settled(
        offset: Double, contentHeight: Double, viewportHeight: Double, topInset: Double, bottomInset: Double, atEnd: Bool, wanted: Bool
    ) -> (offset: Double?, atEnd: Bool) {
        guard viewportHeight > 0, contentHeight > 0 else { return (nil, atEnd) }
        let end = maxOffset(contentHeight: contentHeight, viewportHeight: viewportHeight, topInset: topInset, bottomInset: bottomInset)
        if offset > end + 1 { return (end, true) }
        if atEnd, wanted, end > -topInset { return (offset < end - 1 ? end : nil, true) }
        return (nil, isAtEnd(contentHeight: contentHeight, visibleMaxY: offset + viewportHeight - bottomInset,
                             visibleHeight: viewportHeight - topInset - bottomInset, previouslyAtEnd: atEnd, userScrolling: false))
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

    /// Whether the viewport is near the top of a conversation taller than the viewport (#2427): two screens ahead, so a page is here before a
    /// fling is.
    static func isNearTop(offsetY: Double, topInset: Double, contentHeight: Double, viewportHeight: Double) -> Bool {
        guard viewportHeight > 0, contentHeight > viewportHeight else { return false }
        let runway = min(viewportHeight * 2, (contentHeight - viewportHeight) * 0.5)
        return (offsetY + topInset) <= max(topLoadThreshold, runway)
    }

    /// Whether the rows do not fill the viewport: such a list is at its top and its end at once.
    static func isUnderfilled(contentHeight: Double, viewportHeight: Double) -> Bool {
        viewportHeight > 0 && contentHeight > 0 && contentHeight <= viewportHeight + 1
    }

    /// Whether the list is as far up as it goes.
    static func isAtTop(offsetY: Double, topInset: Double) -> Bool { offsetY + topInset <= 1 }

    /// Whether a reader near the top may be given an earlier page: only one who scrolled there by hand (#2427). `atEnd` may still hold at the very
    /// top (`atTop`) of a list hardly taller than the screen, and always does in an under-filled one: there the scroll alone asks.
    static func shouldLoadOlderAtTop(userHasScrolled: Bool, atEnd: Bool, restoringAnchor: Bool, atTop: Bool = false) -> Bool {
        userHasScrolled && (!atEnd || atTop) && !restoringAnchor
    }

    struct RowPlace: Equatable { let id: String; let minY: Double }
    /// How far a prepend moved what is being read. `before`: the rows on screen as the page landed, topmost first. `after`: where a row is now
    /// (nil: gone, as a run that took in older calls). The first one still here tells it: the content's own growth (`grown`) also counts what came
    /// in below the reader, so it is used only when none of them is left.
    static func prependShift(before: [RowPlace], after: (String) -> Double?, grown: Double) -> Double {
        for r in before { if let y = after(r.id) { return y - r.minY } }
        return grown
    }

    /// Decides when the next older page is asked for as the reader scrolls up. One page per cursor, and a bounded chain of pages that add
    /// little height (folded runs), so a parked reader never pulls a whole history. A new drag starts a new chain.
    struct OlderGate {
        static let maxChain = 4
        private var chained = 0
        private var asked: String?
        private var drag = 0

        /// `inside`: near the top. `ready`: the reader and the connection allow a request now (false while a failure waits for Retry).
        mutating func shouldAsk(inside: Bool, ready: Bool, cursor: String?, drag: Int) -> Bool {
            if drag != self.drag { self.drag = drag; chained = 0; asked = nil }
            guard inside else { chained = 0; asked = nil; return false }
            guard ready else { asked = nil; return false }
            guard let cursor, cursor != asked, chained < Self.maxChain else { return false }
            asked = cursor
            chained += 1
            return true
        }
    }

    /// A long reply can span several screens. Keep the fraction read within that reply
    /// when lines wrap again, but preserve the actual gap if its top is below the inset.
    struct ReadingAnchor {
        let id: String
        let width: Double
        let row: CGRect
        let visibleTop: Double

        func offset(after newRow: CGRect, width newWidth: Double, topInset: Double, end: Double) -> Double? {
            guard width > 0, newWidth > 0, abs(newWidth - width) >= 0.5,
                  row.height > 0, newRow.height > 0 else { return nil }
            let depth = visibleTop - row.minY
            let adjusted = depth > 0 ? depth / row.height * newRow.height : depth
            return min(end, max(-topInset, newRow.minY + adjusted - topInset))
        }
    }

    /// Where a list is: `visible` is what is left of the screen between its insets.
    struct Place: Equatable {
        var offset, height, viewport, visible: Double
        var width: Double = 0
        func sameRoom(_ o: Place) -> Bool {
            abs(width - o.width) < 0.5 && abs(viewport - o.viewport) < 0.5 && abs(visible - o.visible) < 0.5
        }
    }
    /// Whether the list went up by itself, as with a scroll of VoiceOver's or a keyboard's: up, with all else as it was. A page landing changes the
    /// content; the bars and the composer settling as a thread opens change the room; and a list that fits on the screen has nowhere to go.
    static func movedUp(_ now: Place, from: Place?) -> Bool {
        guard let from, now.height > now.visible + 1 else { return false }
        return abs(now.height - from.height) < 0.5 && now.sameRoom(from) && now.offset < from.offset - 1
    }

    /// Whether such a scroll took its reader away from the end. A finger is known to be theirs from its first point; here only the way up tells, and just
    /// after the room changed (the thread opened, the keyboard came) it is as likely the layout. `roomFor`: the seconds it has been as it is, which a reply
    /// coming in does not change (no matter, where UIKit says it is a scroll); `below`: what is under the bottom edge now. The first point counts: a reply's next words come 50 ms later and would
    /// end the scroll there. Whether they are still near enough to be at the end is said once it is over (`settled`).
    static func leftEnd(_ now: Place, from: Place?, roomFor: Double, below: Double) -> Bool {
        roomFor > 0.5 && movedUp(now, from: from) && below > 1
    }

    /// Maximum automatic older-page fetches on thread open to fill an under-full viewport (#2425).
    static let maxInitialFillPages = 5
    /// The same for a reader who cannot drag a list that does not scroll (VoiceOver, Switch Control): there is no gesture to go on with.
    static let maxAssistedFillPages = 20

    /// Whether an open thread should automatically fetch an earlier page because folded/short entries
    /// leave the viewport under-filled while older history is still available (#2425).
    static func shouldAutoFillViewport(
        contentHeight: Double, viewportHeight: Double,
        hasOlder: Bool, loaded: Bool, fullWindowReady: Bool, pagesFetched: Int, assisted: Bool = false
    ) -> Bool {
        guard hasOlder, loaded, fullWindowReady, pagesFetched < (assisted ? maxAssistedFillPages : maxInitialFillPages) else { return false }
        guard viewportHeight > 0, contentHeight > 0 else { return false }
        return contentHeight < viewportHeight
    }
}
