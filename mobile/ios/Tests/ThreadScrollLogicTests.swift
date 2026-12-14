import Foundation

var passed = 0
var failed = 0

func check(_ cond: Bool, _ name: String, _ got: Any = "") {
    if cond {
        passed += 1
    } else {
        failed += 1
        print("FAIL \(name): got \(got)")
    }
}

// 1. Short content that fits in the viewport is always at end.
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 300, visibleMaxY: 300, visibleHeight: 600, previouslyAtEnd: false, userScrolling: true),
    "short content is always at end"
)

// 2. While user is dragging up from the bottom, detach after 18pt (not 80pt) so streaming doesn't fight their drag.
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 2000, visibleMaxY: 1990, visibleHeight: 600, previouslyAtEnd: true, userScrolling: true) == true,
    "small 10pt jitter still at end"
)
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 2000, visibleMaxY: 1975, visibleHeight: 600, previouslyAtEnd: true, userScrolling: true) == false,
    "25pt upward user drag detaches immediately"
)

// 3. When idle (not user scrolling), content growth burst up to 80pt keeps atEnd true so auto-scroll follows.
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 2000, visibleMaxY: 1940, visibleHeight: 600, previouslyAtEnd: true, userScrolling: false) == true,
    "60pt content growth while idle stays pinned"
)
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 2000, visibleMaxY: 1900, visibleHeight: 600, previouslyAtEnd: true, userScrolling: false) == false,
    "100pt gap while idle is not at end"
)

// 4. Re-attaching from scrolled-up requires getting within 24pt of the bottom.
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 2000, visibleMaxY: 1960, visibleHeight: 600, previouslyAtEnd: false, userScrolling: true) == false,
    "40pt from bottom does not re-attach"
)
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 2000, visibleMaxY: 1980, visibleHeight: 600, previouslyAtEnd: false, userScrolling: false) == true,
    "20pt from bottom re-attaches"
)

// 5. Auto-scroll NEVER fires while user is touching/dragging/decelerating, even if still atEnd.
check(
    ThreadScrollLogic.shouldAutoScrollToBottom(atEnd: true, userScrolling: true, restoringAnchor: false) == false,
    "never auto-scroll while user scrolling"
)
check(
    ThreadScrollLogic.shouldAutoScrollToBottom(atEnd: true, userScrolling: false, restoringAnchor: true) == false,
    "never auto-scroll while restoring mid-scroll anchor"
)
check(
    ThreadScrollLogic.shouldAutoScrollToBottom(atEnd: false, userScrolling: false, restoringAnchor: false) == false,
    "never auto-scroll when scrolled up"
)
check(
    ThreadScrollLogic.shouldAutoScrollToBottom(atEnd: true, userScrolling: false, restoringAnchor: false, hasPendingAsk: true) == false,
    "never auto-scroll over pending ask target"
)
check(
    ThreadScrollLogic.shouldAutoScrollToBottom(atEnd: true, userScrolling: false, restoringAnchor: false) == true,
    "auto-scroll allowed when idle at bottom"
)

// 6. Restored anchor pinning only runs during restore or one-shot initial expansion, never after user scrolls.
check(
    ThreadScrollLogic.shouldPinRestoredAnchor(
        atEnd: false, anchorEntryId: "e5", restoringAnchor: false, expandingInitialWindow: true, userHasScrolled: false, containsAnchor: true
    ) == true,
    "pin anchor during initial 10->40 window expansion"
)
check(
    ThreadScrollLogic.shouldPinRestoredAnchor(
        atEnd: false, anchorEntryId: "e5", restoringAnchor: false, expandingInitialWindow: false, userHasScrolled: false, containsAnchor: true
    ) == false,
    "do not snap back to stale anchor on new bottom messages after expansion"
)
check(
    ThreadScrollLogic.shouldPinRestoredAnchor(
        atEnd: false, anchorEntryId: "e5", restoringAnchor: true, expandingInitialWindow: true, userHasScrolled: true, containsAnchor: true
    ) == false,
    "never snap back once user has scrolled"
)

// 7. Anchor estimation on idle picks proportionate entry id without relying on VStack onAppear.
let ids = ["e0", "e1", "e2", "e3", "e4", "e5", "e6", "e7", "e8", "e9"]
check(
    ThreadScrollLogic.estimateAnchorEntryId(visibleMinY: 0, contentHeight: 1000, entryIds: ids) == "e0",
    "top of list maps to first entry"
)
check(
    ThreadScrollLogic.estimateAnchorEntryId(visibleMinY: 500, contentHeight: 1000, entryIds: ids) == "e5",
    "midpoint maps to middle entry"
)
check(
    ThreadScrollLogic.estimateAnchorEntryId(visibleMinY: 999, contentHeight: 1000, entryIds: ids) == "e9",
    "near bottom clamps to last entry"
)
check(
    ThreadScrollLogic.estimateAnchorEntryId(visibleMinY: 100, contentHeight: 1000, entryIds: []) == nil,
    "empty list yields nil anchor"
)

// 8. Reply swipe velocity gate rejects vertical & diagonal drags immediately.
check(
    ThreadScrollLogic.shouldBeginReplySwipe(velocityX: 400, velocityY: 50, hasReplyRef: true) == true,
    "clear rightward swipe begins reply"
)
check(
    ThreadScrollLogic.shouldBeginReplySwipe(velocityX: 400, velocityY: 50, hasReplyRef: false) == false,
    "no reply ref never begins swipe"
)
check(
    ThreadScrollLogic.shouldBeginReplySwipe(velocityX: -400, velocityY: 10, hasReplyRef: true) == false,
    "leftward swipe rejected"
)
check(
    ThreadScrollLogic.shouldBeginReplySwipe(velocityX: 40, velocityY: 500, hasReplyRef: true) == false,
    "vertical scroll rejected"
)
check(
    ThreadScrollLogic.shouldBeginReplySwipe(velocityX: 180, velocityY: 120, hasReplyRef: true) == false,
    "diagonal thumb scroll rejected"
)

print("ThreadScrollLogicTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
