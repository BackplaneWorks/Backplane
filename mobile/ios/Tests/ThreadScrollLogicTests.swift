import CoreGraphics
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

// Latest during an upward fling. The final pre-tap sample and a later
// momentum sample both say false, so a Boolean geometry observer won't fire.
var latestY = 1400.0
func latestGeometry() -> Bool {
    ThreadScrollLogic.isAtEnd(contentHeight: 3000, visibleMaxY: latestY + 600, visibleHeight: 600,
                              previouslyAtEnd: false, userScrolling: true)
}
check(!latestGeometry(), "Latest starts visible")
let interrupted = ThreadScrollLogic.jumpToLatest(contentHeight: 3000, viewportHeight: 600, topInset: 0, bottomInset: 0) { target in
    check(target == 2400, "tap targets the last row during a fling")
    latestY -= 100
    return latestY
}
check(interrupted == false && !latestGeometry(), "continued upward momentum must not hide Latest")
let arrived = ThreadScrollLogic.jumpToLatest(contentHeight: 3200, viewportHeight: 600, topInset: 46, bottomInset: 34) { target in
    latestY = target
    return latestY
}
check(arrived == true && latestY == 2634, "retry follows new rows and the current bottom inset")
check(ThreadScrollLogic.jumpToLatest(contentHeight: 3200, viewportHeight: 600, topInset: 46, bottomInset: 34) { target in
    target - 0.5
} == true, "subpixel rounding within 1pt confirms arrival")
check(ThreadScrollLogic.jumpToLatest(contentHeight: 3200, viewportHeight: 600, topInset: 46, bottomInset: 34) { target in
    target - 2
} == false, "shortfall beyond 1pt keeps Latest available")
check(ThreadScrollLogic.jumpToLatest(contentHeight: 100, viewportHeight: 600, topInset: 46, bottomInset: 34) {
    check($0 == -46, "short list uses its top inset")
    return $0
} == true, "short list is already at Latest")
check(ThreadScrollLogic.jumpToLatest(contentHeight: 3000, viewportHeight: 0, topInset: 0, bottomInset: 0) {
    check(false, "no scroll during layout")
    return $0
} == nil, "wait for a measured viewport")
check(ThreadScrollLogic.jumpToLatest(contentHeight: 0, viewportHeight: 600, topInset: 0, bottomInset: 0) {
    check(false, "no scroll before content is measured")
    return $0
} == nil, "wait for measured content")

// LatestJump state machine: scheduling, cancellation, streaming/prepend, passive-update suppression,
// detached fallback abandonment, and fingerless scroll interruption (iOS 18 and iOS 17 paths).
do {
    var jump = ThreadScrollLogic.LatestJump()
    var atEnd = false
    var unread = 3
    var savedAnchorAtEnd = false
    var offsetY = 1400.0

    // Tap during upward fling (finger lifted, decelerating): tries immediate move, blocks passive updates.
    jump.begin()
    check(jump.pending && jump.blocksPassiveUpdates, "pending jump blocks passive atEnd/anchor writes")
    check(!jump.allowsWantReschedule, "streaming wantEnd does not postpone pending settle")
    check(!jump.allowsPrependCapture, "in-flight prepend does not capture during pending jump")
    check(!jump.allowsTakenCancel, "residual fling taken() does not cancel pending jump")

    // Transient near-bottom sample during pending jump must not clear unread or persist atEnd.
    if !jump.blocksPassiveUpdates {
        atEnd = true; unread = 0; savedAnchorAtEnd = true
    }
    check(!atEnd && unread == 3 && !savedAnchorAtEnd, "transient near-bottom sample blocked while pending")

    // While still decelerating, resolve waits without clearing pending.
    let stillFlinging = jump.resolve(canSettle: false, contentHeight: 3000, viewportHeight: 600, topInset: 0, bottomInset: 0) { y in
        check(false, "resolve must not move while still decelerating")
        return y
    }
    check(stillFlinging == .waiting && jump.pending, "decelerating settle keeps Latest pending")

    // At rest with unmeasured viewport, resolve keeps waiting.
    let unmeasured = jump.resolve(canSettle: true, contentHeight: 3000, viewportHeight: 0, topInset: 0, bottomInset: 0) { $0 }
    check(unmeasured == .waiting && jump.pending, "unmeasured viewport keeps Latest pending")

    // Once at rest, resolve moves to latest (including new rows and bottom inset) and confirms arrival.
    let settled = jump.resolve(canSettle: true, contentHeight: 3200, viewportHeight: 600, topInset: 46, bottomInset: 34) { target in
        offsetY = target
        return offsetY
    }
    check(settled == .arrived && !jump.pending && offsetY == 2634, "at-rest settle arrives and clears pending")
    if settled == .arrived { atEnd = true; unread = 0; savedAnchorAtEnd = true }
    check(atEnd && unread == 0 && savedAnchorAtEnd, "confirmed arrival updates atEnd, unread, and anchor")
    check(jump.allowsWantReschedule && jump.allowsPrependCapture && jump.allowsTakenCancel && !jump.blocksPassiveUpdates,
          "clearing pending restores normal streaming, prepend, and passive updates")
}

// Failed confirmation at rest preserves Latest button & unread and signals anchor refresh.
do {
    var jump = ThreadScrollLogic.LatestJump()
    let atEnd = false
    let unread = 2
    var anchorRefreshed = false
    jump.begin()
    let failed = jump.resolve(canSettle: true, contentHeight: 3000, viewportHeight: 600, topInset: 0, bottomInset: 0) { _ in 1300 }
    check(failed == .failed && !jump.pending, "shortfall at rest returns .failed and clears pending")
    if failed == .failed { anchorRefreshed = true }
    check(!atEnd && unread == 2 && anchorRefreshed, "failed Latest keeps button/unread and refreshes anchor")
}

// Detached fallback abandonment clears pending so Latest never gets stuck.
do {
    var jump = ThreadScrollLogic.LatestJump()
    jump.begin()
    check(jump.pending, "fallback tap starts pending")
    jump.cancel()
    check(!jump.pending && jump.allowsWantReschedule && !jump.blocksPassiveUpdates,
          "abandoned detached settle clears pending and unblocks updates")
    check(jump.resolve(canSettle: true, contentHeight: 3000, viewportHeight: 600, topInset: 0, bottomInset: 0) { $0 } == nil,
          "cancelled jump does not resolve later")
}

// One tap takes over a held pan or fling in either direction. No idle tick is needed.
for touching in [true, false] {
    for velocity in [-35.0, 35.0] {
        var jump = ThreadScrollLogic.LatestJump()
        var held = touching, speed = velocity, y = 900.0
        jump.begin()
        let arrived = ThreadScrollLogic.LatestJump.interrupt(touching: touching, cancelPan: {
            check(held, "cancel only an active pan")
            held = false
        }, stop: {
            check(!held, "pan cannot restart deceleration")
            speed = 0
        }, move: {
            ThreadScrollLogic.jumpToLatest(contentHeight: 3000, viewportHeight: 600, topInset: 0, bottomInset: 0) {
                check(speed == 0, "stop before moving")
                y = $0
                return y
            }
        })
        check(arrived && y == 2400, "first tap reaches the end synchronously")
        if jump.allowsTakenCancel { jump.cancel() }
        y += speed
        check(jump.pending && y == 2400, "old motion cannot pull back")
        let result = jump.resolve(canSettle: true, contentHeight: 3100, viewportHeight: 644, topInset: 0, bottomInset: 0) {
            y = $0
            return y
        }
        check(result == .arrived && y == 2456, "follow through dock resize and new content")
        jump.begin()
        jump.cancel()
        check(!jump.pending, "new drag supersedes tap")
    }
}

// UIKit may have finished a new flick before its SwiftUI phase is delivered.
do {
    var jump = ThreadScrollLogic.LatestJump()
    jump.begin()
    check(jump.ignoreDragPhase(dragging: false), "discard a late phase from the cancelled pan")
    jump.touchBegan()
    check(!jump.ignoreDragPhase(dragging: false), "a fresh flick takes over even after finger lift")
    jump.cancel()
    jump.begin()
    check(jump.ignoreDragPhase(dragging: false), "a second tap supersedes the previous flick")
    check(!jump.ignoreDragPhase(dragging: true), "an active indirect pan also takes over")
}

// Newer fingerless/system upward scroll cancels pending jump; residual fling samples and keyboard settles do not.
do {
    var jump = ThreadScrollLogic.LatestJump()
    jump.begin()
    let p2400 = ThreadScrollLogic.Place(offset: 2400, height: 3000, viewport: 600, visible: 600)
    let p2200 = ThreadScrollLogic.Place(offset: 2200, height: 3000, viewport: 600, visible: 600)
    let p1300 = ThreadScrollLogic.Place(offset: 1300, height: 3000, viewport: 600, visible: 600)
    check(!jump.shouldCancelOnRestMove(p1300, from: nil, decelerating: false, scrolledForThem: false, fingerless: true, roomFor: 2),
          "first rest sample after tap establishes baseline without cancelling")
    check(!jump.shouldCancelOnRestMove(p2200, from: p2400, decelerating: true, scrolledForThem: false, fingerless: true, roomFor: 2),
          "residual decelerating sample does not cancel pending Latest")
    check(!jump.shouldCancelOnRestMove(p2200, from: p2400, decelerating: false, scrolledForThem: false, fingerless: false, roomFor: 0.2),
          "recent room change (keyboard/bars settling) does not cancel pending Latest")
    check(jump.shouldCancelOnRestMove(p2200, from: p2400, decelerating: false, scrolledForThem: false, fingerless: true, roomFor: 0.2),
          "new VoiceOver or keyboard upward scroll cancels pending Latest")
    check(jump.shouldCancelOnRestMove(p1300, from: nil, decelerating: false, scrolledForThem: true, fingerless: false, roomFor: 0),
          "new status-bar or system scroll animation cancels pending Latest")
    // Legacy iOS 17.0-17.3 status-bar scroll: scrolledForThem is unavailable and fingerless is false,
    // but an upward move in a steady room (2400 -> 1300) still cancels pending Latest.
    check(jump.shouldCancelOnRestMove(p1300, from: p2400, decelerating: false, scrolledForThem: false, fingerless: false, roomFor: 2),
          "legacy iOS 17.0-17.3 status-bar upward scroll cancels pending Latest")
    jump.cancel()
    check(jump.resolve(canSettle: true, contentHeight: 3000, viewportHeight: 600, topInset: 0, bottomInset: 0) { _ in
        check(false, "cancelled Latest must not jump back down after legacy status-bar scroll")
        return 2400
    } == nil, "settled retry does not override cancelled legacy status-bar scroll")
}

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

// 9. Reaching the top by hand loads one earlier page (#2427).
check(ThreadScrollLogic.isNearTop(offsetY: 12, topInset: 0, contentHeight: 1600, viewportHeight: 700), "near the top of a scrollable list")
check(ThreadScrollLogic.isNearTop(offsetY: -20, topInset: 44, contentHeight: 1600, viewportHeight: 700), "top inset counted")
check(ThreadScrollLogic.isNearTop(offsetY: 300, topInset: 0, contentHeight: 1600, viewportHeight: 700), "prefetch before reaching the edge")
check(!ThreadScrollLogic.isNearTop(offsetY: 451, topInset: 0, contentHeight: 1600, viewportHeight: 700), "stay clear of the bottom half")
check(ThreadScrollLogic.isNearTop(offsetY: 1400, topInset: 0, contentHeight: 16000, viewportHeight: 700), "two screens before the top triggers prefetch")
check(!ThreadScrollLogic.isNearTop(offsetY: 1410, topInset: 0, contentHeight: 16000, viewportHeight: 700), "cap runway at two screens")
check(!ThreadScrollLogic.isNearTop(offsetY: 0, topInset: 0, contentHeight: 400, viewportHeight: 700), "a list shorter than the viewport is never near the top")
func mayLoad(_ scrolled: Bool = true, end: Bool = false, restoring: Bool = false, under: Bool = false) -> Bool {
    ThreadScrollLogic.shouldLoadOlderAtTop(userHasScrolled: scrolled, atEnd: end, restoringAnchor: restoring, atTop: under)
}
check(mayLoad(), "a reader who scrolled to the top loads earlier")
check(!mayLoad(false), "first layout at the top loads nothing")
check(!mayLoad(restoring: true), "anchor restore loads nothing")
check(!mayLoad(end: true), "pinned to the end loads nothing")
check(mayLoad(end: true, under: true), "an under-filled list is always at its end: a drag loads")
check(!mayLoad(false, end: true, under: true), "an under-filled list no one touched loads nothing here")
check(ThreadScrollLogic.isUnderfilled(contentHeight: 400, viewportHeight: 700), "rows short of the viewport")
check(!ThreadScrollLogic.isUnderfilled(contentHeight: 900, viewportHeight: 700), "rows past the viewport")
check(!ThreadScrollLogic.isUnderfilled(contentHeight: 0, viewportHeight: 700), "unmeasured is not under-filled")

// 11. The older-page gate: seamless on the first scroll up, one request a page, bounded chains.
do {
    var g = ThreadScrollLogic.OlderGate()
    // A short thread opens inside the runway; nothing is asked, and that must not use up the first scroll (it left "load earlier" on show).
    check(!g.shouldAsk(inside: true, ready: false, cursor: "c1", drag: 0), "opening inside the runway asks nothing")
    check(g.shouldAsk(inside: true, ready: true, cursor: "c1", drag: 1), "the first scroll up asks")
    check(!g.shouldAsk(inside: true, ready: true, cursor: "c1", drag: 1), "the page in flight is asked for once")
    check(!g.shouldAsk(inside: true, ready: true, cursor: nil, drag: 1), "the beginning of the conversation asks nothing")
}
do {
    var g = ThreadScrollLogic.OlderGate(); var pages = 0
    for n in 0..<50 where g.shouldAsk(inside: true, ready: true, cursor: "c\(n)", drag: 1) { pages += 1 }
    check(pages == ThreadScrollLogic.OlderGate.maxChain, "parked at the top, folded pages stop at the cap")
    check(g.shouldAsk(inside: true, ready: true, cursor: "c50", drag: 2), "the next drag goes on")
}
do {
    var g = ThreadScrollLogic.OlderGate(); var pages = 0
    for n in 0..<20 {   // a long read: each page lands above the runway, and the reader comes to it again
        if g.shouldAsk(inside: true, ready: true, cursor: "c\(n)", drag: 1) { pages += 1 }
        _ = g.shouldAsk(inside: false, ready: true, cursor: nil, drag: 1)
    }
    check(pages == 20, "tall pages never reach the cap in one fling")
}
do {
    var g = ThreadScrollLogic.OlderGate()
    check(g.shouldAsk(inside: true, ready: true, cursor: "c1", drag: 1), "asked while online")
    check(!g.shouldAsk(inside: true, ready: false, cursor: "c1", drag: 1), "a failure or a reconnect holds")
    check(g.shouldAsk(inside: true, ready: true, cursor: "c1", drag: 1), "the hub back: the same page is asked again, with no scroll")
}

// 9. A page landing moves the reader by what came in above them, and by nothing that came in below (#2427).
do {
    let on = [ThreadScrollLogic.RowPlace(id: "a", minY: -40), .init(id: "b", minY: 300)]
    let now = ["a": 560.0, "b": 900.0]
    check(ThreadScrollLogic.prependShift(before: on, after: { now[$0] }, grown: 600) == 600, "a page of 600 pt moves by 600")
    check(ThreadScrollLogic.prependShift(before: on, after: { now[$0] }, grown: 700) == 600, "with a reply of 100 pt below in the same layout, still 600")
    check(ThreadScrollLogic.prependShift(before: on, after: { $0 == "b" ? 880 : nil }, grown: 700) == 580, "the top row went into an older run: the next one tells")
    check(ThreadScrollLogic.prependShift(before: on, after: { _ in nil }, grown: 590) == 590, "none left: the growth is all there is")
}

// 10. An opened thread whose folded rows under-fill the viewport fetches earlier pages, up to a cap (#2425).
func fill(_ content: Double, older: Bool = true, loaded: Bool = true, ready: Bool = true, pages: Int = 0) -> Bool {
    ThreadScrollLogic.shouldAutoFillViewport(contentHeight: content, viewportHeight: 700, hasOlder: older, loaded: loaded, fullWindowReady: ready, pagesFetched: pages)
}
check(fill(320), "under-filled viewport with older history fetches")
check(!fill(900), "filled viewport stops fetching")
check(!fill(320, older: false), "no older history stops fetching")
check(!fill(320, loaded: false), "unloaded thread waits")
check(!fill(320, ready: false), "initial window still expanding waits")
check(!fill(320, pages: ThreadScrollLogic.maxInitialFillPages), "page cap bounds the fetches")
check(!fill(0), "unmeasured content waits")
check(ThreadScrollLogic.shouldAutoFillViewport(contentHeight: 320, viewportHeight: 700, hasOlder: true, loaded: true, fullWindowReady: true, pagesFetched: 5, assisted: true)
      && !ThreadScrollLogic.shouldAutoFillViewport(contentHeight: 320, viewportHeight: 700, hasOlder: true, loaded: true, fullWindowReady: true, pagesFetched: 20, assisted: true),
      "a reader who cannot drag it gets more, and that is bounded too")

// 750 pt of content in 700: scrolled to its very top with no finger, the end is 50 pt away, which still counts as being there.
do {
    let atEnd = ThreadScrollLogic.isAtEnd(contentHeight: 750, visibleMaxY: 700, visibleHeight: 700, previouslyAtEnd: true, userScrolling: false)
    check(atEnd, "50 pt from the end is still at it")
    let top = ThreadScrollLogic.isAtTop(offsetY: 0, topInset: 0)
    check(ThreadScrollLogic.isNearTop(offsetY: 0, topInset: 0, contentHeight: 750, viewportHeight: 700), "and in the runway")
    check(ThreadScrollLogic.shouldLoadOlderAtTop(userHasScrolled: true, atEnd: atEnd, restoringAnchor: false, atTop: top), "so a reader who scrolled to the top reads on")
    check(!ThreadScrollLogic.shouldLoadOlderAtTop(userHasScrolled: true, atEnd: atEnd, restoringAnchor: false, atTop: ThreadScrollLogic.isAtTop(offsetY: 50, topInset: 0)), "one at its end does not")
    check(!ThreadScrollLogic.shouldLoadOlderAtTop(userHasScrolled: false, atEnd: atEnd, restoringAnchor: false, atTop: top), "nor one who has not scrolled")
}

// 11. A scroll with no finger on the list is one over the same content, upwards.
func place(_ offset: Double, _ height: Double = 3000, viewport: Double = 800, visible: Double = 700) -> ThreadScrollLogic.Place {
    .init(offset: offset, height: height, viewport: viewport, visible: visible)
}
do {
    var cover = place(500)
    cover.width = 360
    var pane = place(400)
    pane.width = 560
    check(!cover.sameRoom(pane), "opening a pane can change only the width")
    check(!ThreadScrollLogic.movedUp(pane, from: cover), "width reflow is not a reader scroll")
    let row = CGRect(x: 0, y: 300, width: 360, height: 800)
    let wrapped = CGRect(x: 0, y: 200, width: 560, height: 400)
    let mid = ThreadScrollLogic.ReadingAnchor(id: "reply", width: 360, row: row, visibleTop: 500)
    check(mid.offset(after: wrapped, width: 560, topInset: 50, end: 900) == 250, "same quarter of reply after unfolding")
    check(mid.offset(after: wrapped, width: 560, topInset: 50, end: 150) == 150, "clamp to new bottom")
    check(mid.offset(after: wrapped, width: 360.1, topInset: 50, end: 900) == nil, "ignore subpixel changes")
    check(mid.offset(after: wrapped, width: 0, topInset: 50, end: 900) == nil, "ignore transient zero width")
    let gap = ThreadScrollLogic.ReadingAnchor(id: "next", width: 360, row: row, visibleTop: 292)
    check(gap.offset(after: wrapped, width: 560, topInset: 20, end: 900) == 172, "spacing stays in points")
}
check(ThreadScrollLogic.movedUp(place(400), from: place(500)), "a keyboard's scroll up")
check(!ThreadScrollLogic.movedUp(place(600), from: place(500)), "down is no reason to read on")
check(!ThreadScrollLogic.movedUp(place(1100, 3600), from: place(500)), "a page landing is no scroll")
check(!ThreadScrollLogic.movedUp(place(400, 2900), from: place(500)), "nor is a run folding away")
check(!ThreadScrollLogic.movedUp(place(400), from: nil), "nor the first look")
check(!ThreadScrollLogic.movedUp(place(400, visible: 740), from: place(500)), "nor the bars settling as a thread opens")
check(!ThreadScrollLogic.movedUp(place(-300, 120), from: place(-100, 120)), "nor anything in a list that fits on the screen")

// 12. The end of the list, with the keyboard up: 426 pt between the top of the screen and the composer, 116 of them under the bar.
func rest(_ offset: Double, _ height: Double, viewport: Double = 426, atEnd: Bool = false, wanted: Bool = false) -> (offset: Double?, atEnd: Bool) {
    ThreadScrollLogic.settled(offset: offset, contentHeight: height, viewportHeight: viewport, topInset: 116, bottomInset: 0, atEnd: atEnd, wanted: wanted)
}
func maxY(_ height: Double, _ viewport: Double, top: Double = 116) -> Double { ThreadScrollLogic.maxOffset(contentHeight: height, viewportHeight: viewport, topInset: top, bottomInset: 0) }
check(maxY(5890, 426) == 5464, "the last row on the bottom edge")
check(maxY(200, 426) == -116, "a short list has nowhere to go but its top")
// a page of 2716 pt lands under a reader at 3006 as a message of 414 pt leaves the end: 5722 was 258 past it
check(min(3006 + 2716, maxY(5890, 426)) == 5464, "a page landing goes no further than the new end")
check(ThreadScrollLogic.isAtEnd(contentHeight: 5890, visibleMaxY: 6148, visibleHeight: 310, previouslyAtEnd: false, userScrolling: false), "past the end counts as at it")
check(rest(5722, 5890) == (5464, true), "so the list itself has to go back", rest(5722, 5890))
check(rest(5722, 5890, atEnd: true, wanted: true) == (5464, true), "for a reader who follows too")
check(rest(5464, 5890, atEnd: true, wanted: true) == (nil, true) && rest(5464.6, 5890) == (nil, true), "at its end it stays")
check(rest(5163, 5890, atEnd: true, wanted: true) == (5464, true), "the keyboard came up (301 pt less room) under a reader at the end: on to it")
check(rest(5163, 5890, wanted: true) == (nil, false), "one who scrolled up stays where they are")
check(rest(2000, 5890, atEnd: true) == (nil, false), "a run opened, or a message gone to: it stays, and is no longer at its end")
check(rest(2500, 3377, viewport: 727, atEnd: true, wanted: true) == (2650, true), "a thread opened at its end, once the title bar and the home bar came (150 pt): to its end")
check(rest(806, 3261, viewport: 683, wanted: true) == (nil, false), "one opened part way up stays there")
check(rest(5450, 5890) == (nil, true), "near enough is at it")
check(rest(-116, 200, atEnd: true, wanted: true) == (nil, true) && rest(-116, 200) == (nil, true), "a short list rests at its top, which is its end")
check(rest(40, 200) == (-116, true), "and goes back to it")
check(rest(-116, 400) == (nil, false), "400 pt of rows in 310 pt of room: its top is not its end")
check(rest(0, 0, atEnd: true, wanted: true) == (nil, true) && rest(0, 900, viewport: 0, atEnd: false, wanted: true) == (nil, false), "not laid out: nothing to say")
check(!ThreadScrollLogic.movedUp(place(-41, 790, viewport: 565, visible: 449), from: place(74, 790, viewport: 565, visible: 565)), "the bar's inset arriving late is no scroll")

// 13. VoiceOver or a keyboard scrolling up from the end leaves it at once, or the next words of a reply would take the reader back.
check(ThreadScrollLogic.leftEnd(place(2100), from: place(2150), roomFor: 2, below: 200), "well above the end: left")
check(ThreadScrollLogic.leftEnd(place(2298), from: place(2300), roomFor: 2, below: 2), "from its first points, before the next words come")
check(rest(5454, 5890) == (nil, true), "and one that ends 10 pt up is at the end again")
check(!ThreadScrollLogic.leftEnd(place(2300), from: place(2340), roomFor: 2, below: 0), "a list going back to its end leaves nothing")
check(!ThreadScrollLogic.leftEnd(place(2100, 3100), from: place(2150), roomFor: 2, below: 300), "nor rows changing")
check(!ThreadScrollLogic.leftEnd(place(2100, visible: 400), from: place(2150, visible: 400), roomFor: 0.2, below: 500), "nor the list moving about as the keyboard comes")
check(!ThreadScrollLogic.leftEnd(place(2100), from: place(2150), roomFor: 0, below: 200), "nor as the thread opens")

struct SampleRow: Identifiable { let id: String }
let chatRows = ["history", "a", "b", "c"].map { SampleRow(id: $0) }
check(ThreadScrollLogic.unread(0, old: "c", rows: chatRows, atEnd: false) == 0, "history prepend")
check(ThreadScrollLogic.unread(1, old: "a", rows: chatRows, atEnd: false) == 3, "detached burst")
check(ThreadScrollLogic.unread(3, old: "a", rows: chatRows, atEnd: true) == 0, "caught up")

// 14. Empty/short room bounce keeps atEnd pinned, and ChatFeed always allows interactive pull-to-dismiss (#3248).
check(
    ThreadScrollLogic.isAtEnd(contentHeight: 33, visibleMaxY: -80, visibleHeight: 310, previouslyAtEnd: true, userScrolling: true),
    "empty room stays at end even when overscrolling past top beyond userDetachThreshold"
)
check(
    ThreadScrollLogic.settled(offset: -220, contentHeight: 33, viewportHeight: 426, topInset: 116, bottomInset: 0, atEnd: true, wanted: true) == (nil, true),
    "empty room bounced past top remains at end"
)
if let viewsPath = CommandLine.arguments.dropFirst().first {
    let views = try String(contentsOfFile: viewsPath, encoding: .utf8)
    // The SwiftUI view is not linked into these command-line tests.
    let option = views.components(separatedBy: "ForEach(ask.options)").dropFirst()
        .first?.components(separatedBy: ".accessibilityIdentifier(\"data.ask.\" + o.id)").first
    check(option?.contains(".accessibilityAddTraits(isMulti && isOn ? .isSelected : [])") == true,
          "only checked choices on a multiple-answer card have the selected trait")
    if let range = views.range(of: "struct ChatFeed<") {
        var depth = 0, seenBrace = false, end = views.endIndex
        var idx = range.lowerBound
        while idx < views.endIndex {
            let ch = views[idx]
            if ch == "{" { depth += 1; seenBrace = true }
            else if ch == "}" { depth -= 1; if seenBrace && depth == 0 { end = views.index(after: idx); break } }
            idx = views.index(after: idx)
        }
        let chatFeed = String(views[range.lowerBound..<end])
        check(seenBrace && depth == 0, "parsed balanced ChatFeed block")
        check(chatFeed.contains(".scrollBounceBehavior(.always, axes: .vertical)"), "ChatFeed always bounces vertically for empty/short rooms")
        check(chatFeed.contains(".scrollDismissesKeyboard(.interactively)"), "ChatFeed dismisses keyboard interactively on pull")
    } else {
        check(false, "ChatFeed definition found in DataViews.swift")
    }
}

print("ThreadScrollLogicTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
