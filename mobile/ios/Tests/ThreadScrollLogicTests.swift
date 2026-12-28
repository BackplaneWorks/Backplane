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

print("ThreadScrollLogicTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
