import XCTest

// Scrolling up through a conversation with a finger: older pages come by themselves, nothing being read moves, and there is no button to press.
// Needs scripts/mobile/history-rig.sh's hub and relay: HISTORY_LINK (a pairing link through the relay) and HISTORY_CTL (its control URL), else skipped.
// On a simulator without the app (simctl uninstall): what it keeps of these threads from an earlier run changes what there is to load.
#if targetEnvironment(simulator)
final class HistoryUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")

    override func setUp() async throws {
        guard env["HISTORY_LINK"] != nil, env["HISTORY_CTL"] != nil else { throw XCTSkip("Requires HISTORY_LINK and HISTORY_CTL") }
        continueAfterFailure = true
    }
    override func tearDown() async throws {
        if env["HISTORY_CTL"] != nil {
            _ = try? await ctl("mode/")
            _ = try? await ctl("room-extra/r2")
        }
    }

    private func ctl(_ path: String) async throws -> String {
        let (d, _) = try await URLSession.shared.data(from: URL(string: env["HISTORY_CTL"]! + path)!)
        return String(decoding: d, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }
    private func pages(_ thread: String) async throws -> [String] {
        try await ctl("pages").split(separator: "\n").map(String.init).filter { $0.hasPrefix(thread + " ") }
    }
    @MainActor private func shot(_ name: String) {
        guard let dir = env["HISTORY_SHOTS"] else { return }
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: dir).appendingPathComponent(name + ".png"))
    }
    @MainActor private func open(_ thread: String, last: Int, mode: String = "") async throws {
        _ = try await ctl("mode/" + mode); _ = try await ctl("clear")
        app.terminate()
        app.launchEnvironment = ["BACKPLANE_LINK": env["HISTORY_LINK"]!, "BACKPLANE_LINK_KEEP": "1", "BACKPLANE_SELECT": thread]
        if env["HISTORY_SCROLL17"] == "1" { app.launchEnvironment["BACKPLANE_SCROLL17"] = "1" }   // the scrolling code iOS 17 runs
        app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999"]
        app.launch()
        XCTAssertTrue(step(last).waitForExistence(timeout: 25), "\(thread) did not open")
        sleep(3)
    }
    private func step(_ n: Int) -> XCUIElement { app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "Step \(n) ")).firstMatch }
    /// A place on the screen, by way of the home screen's app: by way of ours, each gesture first reads the whole tree, seconds with hundreds of rows.
    private let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    @MainActor private func at(_ y: CGFloat) -> XCUICoordinate { screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: y)) }
    /// A drag that ends at rest: no fling.
    @MainActor private func drag(_ from: CGFloat, _ to: CGFloat) {
        let a = at(from), b = at(to)
        a.press(forDuration: 0.05, thenDragTo: b, withVelocity: .slow, thenHoldForDuration: 0.3)
    }
    /// Up, thrown.
    @MainActor private func fling() {
        at(0.2).press(forDuration: 0.02, thenDragTo: at(0.8), withVelocity: XCUIGestureVelocity(6000), thenHoldForDuration: 0)
    }
    /// Flung until `count` older pages were asked for, then on to the first message. (To look for a row among hundreds takes seconds: not after each.)
    @MainActor private func toBeginning(_ thread: String, count: Int) async throws {
        for _ in 0..<80 { if try await pages(thread).count >= count { break }; fling() }
        for _ in 0..<5 { fling() }
        XCTAssertTrue(step(1).waitForExistence(timeout: 10), "\(thread): reached the beginning")
        XCTAssertGreaterThan(step(1).frame.maxY, 0, "\(thread): and it is on screen")
    }
    @MainActor private func noButton(_ at: String) throws {
        func walk(_ e: XCUIElementSnapshot) {
            if ["data.thread.older", "surface.talk"].contains(e.identifier) || e.label.lowercased() == "load earlier" { XCTFail("\(e.identifier) \(e.label) \(at)") }
            e.children.forEach(walk)
        }
        walk(try app.snapshot())
    }

    /// A thread of one page and a little: slow drags to its beginning, which is there when the reader is.
    @MainActor func testShortThreadReadsToItsBeginning() async throws {
        try await open("short", last: 46)
        try noButton("on opening"); shot("short-open")
        let before = try await pages("short")
        XCTAssertEqual(before, [], "an open loads one page")
        for _ in 0..<12 where !step(1).exists { drag(0.3, 0.65); try noButton("on the way up") }
        sleep(1)
        let after = try await pages("short")
        XCTAssertEqual(after.count, 1, "the rest is read once")
        XCTAssertTrue(step(1).exists, "the beginning is here"); try noButton("at the beginning"); shot("short-up")
    }

    /// A page that lands while the reader is at rest moves nothing on screen.
    @MainActor func testAPageLandsWithoutMovingWhatIsRead() async throws {
        try await open("long", last: 400)
        _ = try await ctl("mode/hold")
        var n = 0
        while try await pages("long").isEmpty, n < 40 { drag(0.3, 0.7); n += 1 }
        let asked = try await pages("long").count
        XCTAssertEqual(asked, 1, "asked for ahead of the top")
        XCTAssertLessThan(step(369).frame.maxY, 0, "the first message held is still out of sight")
        // a row in view, measured before the page is here and after
        let row = try XCTUnwrap((361...400).map(step).first { $0.exists && $0.frame.midY > app.frame.height * 0.3 && $0.frame.midY < app.frame.height * 0.6 })
        XCTAssertFalse(step(340).exists, "measured before the page landed")
        let y = row.frame.minY, name = row.label; shot("long-before"); _ = try await ctl("mode/tail")   // with new replies coming in below at the same time
        XCTAssertTrue(step(340).waitForExistence(timeout: 8), "the page landed"); sleep(1)
        XCTAssertEqual(row.frame.minY, y, accuracy: 1, "\(name) moved"); shot("long-after"); try noButton("in a long thread")
        let still = try await pages("long").count
        XCTAssertLessThanOrEqual(still, 2, "a reader at rest does not pull the history")
    }

    /// Flung to the very beginning: every page once, in order, and it stops there.
    @MainActor func testFlingToTheBeginning() async throws {
        try await open("fling", last: 400)
        try await toBeginning("fling", count: 12)   // 400 messages: the first 32, then twelve pages
        let all = try await pages("fling")
        XCTAssertEqual(all.count, Set(all).count, "a page was asked for twice: \(all)")
        XCTAssertEqual(all.count, 12, "\(all)")
        let at = all.compactMap { Int($0.split(separator: " ")[1]) }   // the hub's cursors are places in the thread, 32 a page
        XCTAssertTrue(zip(at, at.dropFirst()).allSatisfy { $0 - $1 == 32 }, "in order, none left out: \(at)")
        for _ in 0..<3 { fling() }
        let end = try await pages("fling").count
        XCTAssertEqual(end, all.count, "nothing is asked past the beginning"); try noButton("at the beginning"); shot("long-beginning")
        // only the newest entries are kept on the phone: closed and opened again, the way back up starts where they do
        XCUIDevice.shared.press(.home); sleep(4)
        try await open("fling", last: 400)
        try await toBeginning("fling", count: 9)   // at most 128 of them kept
        shot("reopened")
        let again = try await pages("fling")
        XCTAssertEqual(again.count, Set(again).count, "a page was asked for twice: \(again)")
    }

    /// Pages that fold into one row: bounded, and the next drag goes on.
    @MainActor func testFoldedRunIsBounded() async throws {
        try await open("runs", last: 302)
        let opened = try await pages("runs").count
        XCTAssertLessThanOrEqual(opened, 5, "filling an empty screen is bounded")
        for _ in 0..<6 where !step(1).exists { drag(0.35, 0.6); sleep(2) }
        XCTAssertTrue(step(1).exists, "a drag reads on through a folded run"); shot("runs")
    }

    /// Where the rows whose label has `text` are, of those well on screen: one snapshot of the whole tree.
    @MainActor private func places(_ text: String) throws -> [String: CGFloat] {
        var out: [String: CGFloat] = [:]; let h = app.frame.height
        func walk(_ e: XCUIElementSnapshot) {
            if e.label.contains(text), e.frame.minY > h * 0.2, e.frame.maxY < h * 0.75, out[e.label] == nil { out[e.label] = e.frame.minY }
            for c in e.children { walk(c) }
        }
        walk(try app.snapshot()); return out
    }
    /// The page that fills a part-empty screen on opening may land once the reader has opened a run and gone up in it: it moves nothing then either.
    @MainActor func testTheFillingPageKeepsTheReadersPlace() async throws {
        try await open("runs", last: 302, mode: "hold")
        let asked = try await pages("runs").count
        XCTAssertEqual(asked, 1, "the screen is part empty: a page is on its way")
        let folds = app.buttons.matching(NSPredicate(format: "label CONTAINS 'tool calls'"))
        folds.firstMatch.tap(); sleep(1)
        drag(0.3, 0.6); drag(0.3, 0.6); sleep(1)
        let before = try places("kicad-cli pcb drc board"), n = folds.count; shot("fill-before")
        XCTAssertGreaterThan(before.count, 2, "a run is open and on screen")
        let end = try places("Step 302 done")
        XCTAssertTrue(end.isEmpty, "and the reader has gone up in it")
        _ = try await ctl("mode/"); sleep(4)
        let after = try places("kicad-cli pcb drc board"); shot("fill-after")
        XCTAssertGreaterThan(folds.count, n, "the page landed, as a run of its own")
        let both = Set(before.keys).intersection(after.keys)
        XCTAssertGreaterThan(both.count, 2, "still what was being read: \(before) \(after)")
        for k in both { XCTAssertEqual(before[k]!, after[k]!, accuracy: 1, "\(k) moved") }
    }

    /// Retry shows only for a real failure, and works.
    @MainActor func testRetryOnlyOnFailure() async throws {
        try await open("fail", last: 400)
        let retry = app.buttons["data.thread.older.retry"]
        XCTAssertFalse(retry.exists)
        _ = try await ctl("mode/fail")
        for _ in 0..<40 where !retry.exists { drag(0.3, 0.7) }
        XCTAssertTrue(retry.waitForExistence(timeout: 5), "a refused page offers Retry"); shot("failed")
        let refused = try await pages("fail").count
        drag(0.3, 0.6); sleep(1)
        let held = try await pages("fail").count
        XCTAssertEqual(held, refused, "a failure is not hammered")
        _ = try await ctl("mode/"); retry.tap()
        XCTAssertTrue(step(340).waitForExistence(timeout: 8), "Retry reads the page"); XCTAssertFalse(retry.exists)
        // the hub gone: up to the top of what is held, then it comes back and the reading goes on by itself
        _ = try await ctl("mode/cut")
        for _ in 0..<30 where !retry.exists { fling() }
        XCTAssertTrue(retry.waitForExistence(timeout: 10), "an unreachable hub offers Retry"); shot("offline")
        let held2 = try await pages("fail").count
        _ = try await ctl("mode/")
        XCTAssertTrue(retry.waitForNonExistence(timeout: 20), "the hub is back: no Retry"); sleep(3)
        let resumed = try await pages("fail").count
        XCTAssertGreaterThan(resumed, held2, "and the page is read with no touch"); shot("resumed")
    }

    /// Backgrounding a room while the connection drops must never blank the messages or lose the composer draft,
    /// and reconnecting must immediately refresh and display newly arrived posts.
    @MainActor func testRoomResumesWithoutBlanking() async throws {
        _ = try await ctl("mode/")
        _ = try await ctl("room-extra/r2")
        app.terminate()
        app.launchEnvironment = ["BACKPLANE_LINK": env["HISTORY_LINK"]!, "BACKPLANE_OPEN_URL": "backplane://room/r2"]
        if env["HISTORY_SCROLL17"] == "1" { app.launchEnvironment["BACKPLANE_SCROLL17"] = "1" }
        app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999", "-data.drafts", "{}"]
        app.launch()
        let composer = app.descendants(matching: .any).matching(identifier: "data.room.composer").firstMatch
        let last = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Room message 40'")).firstMatch
        XCTAssertTrue(last.waitForExistence(timeout: 25))
        XCTAssertTrue(composer.waitForExistence(timeout: 5))
        composer.tap()
        composer.typeText("34567")
        XCTAssertEqual(composer.value as? String, "34567", "draft should be in the composer before backgrounding")

        let marker = "Room refreshed \(Int(Date().timeIntervalSince1970))"
        let encodedMarker = marker.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? marker
        XCUIDevice.shared.press(.home)
        _ = try await ctl("mode/cut")
        _ = try await ctl("room-extra/r2/" + encodedMarker)
        try await Task.sleep(for: .milliseconds(500))
        app.activate()
        XCTAssertTrue(last.exists)
        XCTAssertFalse(last.waitForNonExistence(timeout: 3.5), "a failed poll erased the room")
        XCTAssertEqual(composer.value as? String, "34567")

        let before = Int(try await ctl("room-reads/r2")) ?? 0
        _ = try await ctl("mode/")
        let refreshed = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", marker)).firstMatch
        XCTAssertTrue(refreshed.waitForExistence(timeout: 12), "the room did not refresh and show the new post on reconnect")
        let after = Int(try await ctl("room-reads/r2")) ?? 0
        XCTAssertGreaterThan(after, before, "the room did not complete a fresh room.posts read on reconnect")
        XCTAssertTrue(last.exists)
        XCTAssertEqual(composer.value as? String, "34567")
    }
}
#endif
