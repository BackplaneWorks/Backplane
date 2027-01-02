import XCTest

// Opening a thread shows its newest message, right over the composer, in every way a thread is opened, and it stays there while the agent writes. Needs
// scripts/mobile/history-rig.sh started with END=1 (HISTORY_LINK, HISTORY_CTL), as HistoryUITests does; the app itself says how far from its end each list
// is (EndGate.swift, BP_END_LOG). END_ROUNDS: how often each way is taken (default 1); END_SECONDS: how long each is watched, 3 (default) or 10.
// END_SHARD: which part of the rounds this simulator takes, so that several can share a long run, each behind a relay of its own.
#if targetEnvironment(simulator)
final class OpenAtEndUITests: XCTestCase {
    private enum Way: String, CaseIterable { case list, notification, link, running, background, cold, slow, worse, unread }
    private struct Opening { var way: String, thread: String, up: Bool, gaps: [Double: Double] = [:], worst = 0.0, off = 0, why = "" }

    private let env = ProcessInfo.processInfo.environment
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
    private let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    private let log = NSTemporaryDirectory() + "end-\(UUID().uuidString).jsonl"
    private var seconds: Double { Double(env["END_SECONDS"] ?? "") ?? 3 }
    private var rounds: Int { Int(env["END_ROUNDS"] ?? "") ?? 1 }
    private var all: [Opening] = []
    private var left: Set<String> = []   // threads left while reading further up

    override func setUp() async throws {
        guard env["HISTORY_LINK"] != nil, env["HISTORY_CTL"] != nil else { throw XCTSkip("Requires HISTORY_LINK and HISTORY_CTL") }
        continueAfterFailure = true
    }
    override func tearDown() async throws { if env["HISTORY_CTL"] != nil { _ = try? await ctl("net/0/0") } }

    private func ctl(_ path: String) async throws { _ = try await URLSession.shared.data(from: URL(string: env["HISTORY_CTL"]! + path)!) }
    private func lines() -> [[String: Any]] {
        ((try? String(contentsOfFile: log, encoding: .utf8)) ?? "").split(separator: "\n").compactMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
    }
    @MainActor private func launch(_ more: [String: String] = [:]) {
        app.terminate()
        app.launchEnvironment = ["BACKPLANE_LINK": env["HISTORY_LINK"]!, "BACKPLANE_LINK_KEEP": "1", "BP_END_LOG": log].merging(more) { $1 }
        if env["HISTORY_SCROLL17"] == "1" { app.launchEnvironment["BACKPLANE_SCROLL17"] = "1" }
        app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999"]
        app.launch()
    }
    @MainActor private func go(_ url: String) {
        XCUIDevice.shared.system.open(URL(string: url.replacingOccurrences(of: "backplane://", with: "backplane-gpui://"))!)   // the scheme this app is registered for
        let ask = screen.buttons["Open"]
        if ask.waitForExistence(timeout: 0.6) { ask.tap() }
    }
    /// A thread's row, in the Running section or under its project.
    @MainActor private func row(_ thread: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "identifier IN %@", ["data.section.thread." + thread, "data.thread.row." + thread])).firstMatch
    }
    @MainActor private func at(_ y: CGFloat) -> XCUICoordinate { screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: y)) }
    /// A tap, or a drag to another height.
    @MainActor private func tap(_ p: CGPoint, to y: CGFloat? = nil) {
        let o = screen.coordinate(withNormalizedOffset: .zero), from = o.withOffset(CGVector(dx: p.x, dy: p.y))
        if let y { from.press(forDuration: 0.05, thenDragTo: o.withOffset(CGVector(dx: p.x, dy: y))) } else { from.tap() }
    }
    /// The words in the middle of the screen, as they are drawn: grey values of a part that no bar, button or list beside it reaches.
    @MainActor private func words() throws -> [UInt8] {
        let all = try XCTUnwrap(XCUIScreen.main.screenshot().image.cgImage), w = CGFloat(all.width), h = CGFloat(all.height)
        let part = try XCTUnwrap(all.cropping(to: CGRect(x: w * 0.45, y: h * 0.25, width: w * 0.4, height: h * 0.3)))
        var grey = [UInt8](repeating: 0, count: part.width * part.height)
        grey.withUnsafeMutableBytes {
            CGContext(data: $0.baseAddress, width: part.width, height: part.height, bitsPerComponent: 8, bytesPerRow: part.width, space: CGColorSpaceCreateDeviceGray(),
                      bitmapInfo: CGImageAlphaInfo.none.rawValue)?.draw(part, in: CGRect(x: 0, y: 0, width: part.width, height: part.height))
        }
        return grey
    }
    /// Waits for the app to say that the list is at its end, or has left it.
    @MainActor private func says(end: Bool, from: Int, within: Double) -> Bool {
        let until = Date().addingTimeInterval(within)
        repeat {
            if let l = lines().dropFirst(from).last(where: { $0["end"] != nil || $0["left"] != nil }),
               (l["end"] as? Bool ?? !(l["left"] as? Bool ?? false)) == end, !end || abs(l["gap"] as? Double ?? l["now"] as? Double ?? 9999) <= 8 { return true }
            usleep(200_000)
        } while Date() < until
        return false
    }
    /// The reader goes up by hand, and is there when the thread is left.
    @MainActor private func readUp() {
        at(0.3).press(forDuration: 0.05, thenDragTo: at(0.62), withVelocity: .fast, thenHoldForDuration: 0.1)
        at(0.3).press(forDuration: 0.05, thenDragTo: at(0.62), withVelocity: .fast, thenHoldForDuration: 0.1)
    }
    /// What the app wrote of the opening after the first `from` lines, once it was watched long enough.
    @MainActor private func watch(_ way: String, _ thread: String, from: Int) {
        var o = Opening(way: way, thread: thread, up: left.contains(thread))
        let end = Date().addingTimeInterval(seconds + 25)
        var new: [[String: Any]] = []
        repeat {
            usleep(200_000)
            new = Array(lines().dropFirst(from)).filter { $0["thread"] as? String == thread }
        } while !new.contains { $0["t"] as? Double == seconds } && Date() < end
        guard let run = new.last(where: { $0["why"] != nil })?["open"] as? Int else { XCTFail("\(way): \(thread) did not open"); return }
        for l in new where l["open"] as? Int == run {
            if let w = l["why"] as? String { o.why = w }
            guard let t = l["t"] as? Double else { continue }
            o.gaps[t] = l["gap"] as? Double; o.worst = l["worst"] as? Double ?? 0; o.off = l["off"] as? Int ?? 0
        }
        all.append(o)
        let far = o.gaps.filter { abs($0.value) > 8 }
        if env["END_MEASURE"] != "1" {
            XCTAssertNotNil(o.gaps[seconds], "\(way): \(thread) was not watched to the end")
            XCTAssertTrue(far.isEmpty, "\(way): \(thread)\(o.up ? ", left while reading further up," : "") opened away from its newest message: \(o.gaps)")
        }
        print("OPEN \(all.count) \(way) \(thread) up=\(o.up) \(o.why) " + [0.5, 1, 3, 10].map { "\($0)s=\(o.gaps[$0].map { String(Int($0)) } ?? "-")" }.joined(separator: " ") + " worst=\(Int(o.worst)) off=\(o.off)")
    }
    @MainActor private func leave(_ thread: String, up: Bool) {
        if up { readUp(); left.insert(thread) } else { left.remove(thread) }
        usleep(600_000)
    }
    private func report() {
        for t in [0.5, 1, 3, 10] where t <= seconds {
            let g = all.compactMap { $0.gaps[t] }
            print("RESULT \(t)s: \(g.filter { abs($0) <= 8 }.count) of \(all.count) at the end, furthest \(Int(g.map(abs).max() ?? 0)) pt")
        }
        for w in Set(all.map(\.way)).sorted() {
            let o = all.filter { $0.way == w }
            print("RESULT \(w): \(o.filter { abs($0.gaps[seconds] ?? 9999) <= 8 }.count) of \(o.count) at the end after \(Int(seconds)) s, frames off it \(o.map(\.off).max() ?? 0) at most")
        }
        if let to = env["END_COPY"] { try? FileManager.default.copyItem(atPath: log, toPath: to) }
    }

    @MainActor func testEveryWayIn() async throws {
        launch()
        XCTAssertTrue(row("work1").waitForExistence(timeout: 40), "the list")
        // each way in turn; every second time the thread is one that was left while its reader was further up
        let first = (Int(env["END_SHARD"] ?? "") ?? 0) * rounds
        for round in first..<(first + rounds) {
            for (i, way) in Way.allCases.enumerated() {
                let thread = way == .unread ? "news" : ["work1", "work2", "work3", "rest"][(round + i) % (way == .running || way == .list ? 3 : 4)]
                let n = { self.lines().count }
                var from = n()
                switch way {
                case .list:
                    go("backplane://thread/news"); sleep(1); launch()   // beside the list on a wide screen, so never the thread that is tapped
                    if app.buttons["data.back"].waitForExistence(timeout: 3) { app.buttons["data.back"].tap() }
                    let cell = row(thread)
                    // by its place: asking whether it can be tapped searches every row of the thread beside it, several times over
                    let high = screen.frame.height
                    var spot = cell.waitForExistence(timeout: 20) ? cell.frame : .zero
                    for _ in 0..<4 where spot.isEmpty || spot.maxY > high * 0.85 {
                        tap(CGPoint(x: screen.frame.width * 0.2, y: high * 0.7), to: high * 0.4); spot = cell.exists ? cell.frame : .zero
                    }
                    guard !spot.isEmpty, spot.maxY <= high * 0.85 else { XCTFail("\(thread) is not in the list"); continue }
                    from = n(); tap(CGPoint(x: spot.midX, y: spot.midY))
                case .notification: go("backplane://thread/\(thread)?ask=none")   // what a tap on one calls (DataClient.openPush)
                case .link, .unread: go("backplane://thread/\(thread)")
                case .running:
                    let other = thread == "work1" ? "work2" : "work1"
                    go("backplane://thread/\(other)"); sleep(1); from = n(); go("backplane://thread/\(thread)")
                case .background:
                    go("backplane://thread/\(thread)"); sleep(2); left.remove(thread); XCUIDevice.shared.press(.home); sleep(4); from = n(); app.activate()
                case .cold:
                    go("backplane://thread/\(thread)"); sleep(2)
                    if round % 2 == 1 { leave(thread, up: true) }
                    XCUIDevice.shared.press(.home); sleep(2); from = n(); launch()
                case .slow: try await ctl("net/20000/60"); go("backplane://thread/\(thread)")
                case .worse: try await ctl("net/1500/400"); go("backplane://thread/\(thread)")
                }
                watch(way.rawValue, thread, from: from)
                try await ctl("net/0/0")
                leave(thread, up: (round + i) % 2 == 0)
            }
        }
        report()
    }

    /// An iPhone Duo folded or unfolded a quarter of a second into each opening.
    @MainActor func testFoldWhileOpening() async throws {
        launch(["BACKPLANE_DUO_FRAME": "466x678", "BP_END_FOLD": "1", "BACKPLANE_SELECT": "rest"])
        sleep(6)
        for i in 0..<(rounds * 2) {
            let thread = ["work1", "work2", "rest", "work3"][i % 4], from = lines().count
            go("backplane://thread/\(thread)")
            watch("fold", thread, from: from)
        }
        report()
    }

    /// What must not go to the end: a reader further up stays on the same words while the agent writes, and one tap on Latest brings them back.
    /// The app's own lines and the screen are asked, not the rows: with a long thread loaded, one search through them takes longer than what is checked.
    @MainActor func testReaderFurtherUpStays() async throws {
        launch(["BACKPLANE_SELECT": "work1"])
        XCTAssertTrue(says(end: true, from: 0, within: 40), "opens at its newest message"); sleep(4)
        var from = lines().count
        readUp()
        XCTAssertTrue(says(end: false, from: from, within: 5), "the reader is further up"); sleep(3)
        let before = try words()
        XCTAssertGreaterThan(before.filter { abs(Int($0) - Int(before[0])) > 60 }.count, before.count / 200, "there are words to compare")
        let latest = app.descendants(matching: .any)["data.thread.bottom"].firstMatch
        XCTAssertTrue(latest.waitForExistence(timeout: 20), "Latest is offered")
        let button = latest.frame
        sleep(6)
        let after = try words()
        XCTAssertLessThan(zip(before, after).filter { abs(Int($0) - Int($1)) > 40 }.count, before.count / 500, "what is being read has moved")
        from = lines().count; tap(CGPoint(x: button.midX, y: button.midY))
        XCTAssertTrue(says(end: true, from: from, within: 4), "one tap on Latest")
        from = lines().count; sleep(5)
        XCTAssertTrue(lines().dropFirst(from).allSatisfy { abs($0["now"] as? Double ?? 0) <= 8 && $0["left"] as? Bool != true }, "and the newest message stays in view")
        // a notification of the thread on screen, while its reader is further up (the island's link opens as one does, and names no question)
        from = lines().count; readUp()
        XCTAssertTrue(says(end: false, from: from, within: 5), "the reader is further up again"); sleep(2)
        let hub = try XCTUnwrap(URL(string: env["HISTORY_LINK"]!)), key = "\(hub.host!):\(hub.port!)"
        from = lines().count; go("backplane://island?hub=\(key)&thread=work1&ask=")
        XCTAssertTrue(says(end: true, from: from, within: 6), "a notification shows the newest message")
    }

    /// What a hub sends a phone that has just opened `thread`: the message of 28 links is short at first and grows to a line or two for each title, a card of
    /// updates comes, and 26 messages the phone did not have.
    private func catchUp(_ thread: String, _ turn: Int) async throws {
        func entry(_ id: String, _ text: String, _ more: [String: Any] = [:]) -> [String: Any] {
            ["t": "d", "k": "entry", "thread": thread, "entry": ["id": id, "kind": "assistant", "text": text, "at": 1_990_000_000_000 + turn].merging(more) { $1 }]
        }
        let pills = (0..<28).map { "- [%Backplane Enterprise · helper-\($0 % 6 + 1) · Board launch, wing \($0 / 6 + 1): libraries, nets, orders and the website](backplane://thread/wing\($0))" }.joined(separator: "\n")
        var steps: [[Any]] = [[300, entry("\(thread)-m118", "All started.")]]
        for n in 1...26 { steps.append([12, entry("\(thread)-late\(turn)-\(n)", "Update \(n) of \(turn). " + String(repeating: "Checked the next net. ", count: n % 5))]) }
        steps.append([600, entry("\(thread)-m118", "All started:\n\n" + pills)])
        steps.append([300, entry("\(thread)-card\(turn)", "", ["push": ["summary": "1 needs you", "items": [["id": "c\(turn)", "kind": "needs_you", "badge": "NEEDS YOU", "title": "Board launch", "body": "Pick the connector."]]]])])
        let d = try JSONSerialization.data(withJSONObject: steps)
        try await ctl("play?" + String(decoding: d, as: UTF8.self).addingPercentEncoding(withAllowedCharacters: .alphanumerics)!)
    }
    @MainActor private func caughtUp(_ way: String, _ thread: String, from: Int, _ turn: Int) async throws {
        let until = Date().addingTimeInterval(40)
        while !lines().dropFirst(from).contains(where: { $0["why"] != nil && $0["thread"] as? String == thread }), Date() < until { usleep(100_000) }
        usleep(400_000); try await catchUp(thread, turn)
        watch(way, thread, from: from)
        let now = lines().count
        XCTAssertTrue(says(end: true, from: now, within: 4), "\(way): at the newest message once all of it is there"); sleep(2)
        XCTAssertTrue(lines().dropFirst(now).allSatisfy { abs($0["now"] as? Double ?? 0) <= 8 && $0["left"] as? Bool != true }, "\(way): and it stays")
    }
    /// A bot's own chat, opened with much that is new and a tall message of links near its end that grows late: loaded for the first time, launched into after
    /// its reader was further up, and come back to (after longer than one visit; BP_VISIT_SECONDS makes that 3 s here). A short look elsewhere keeps the place.
    @MainActor func testBotChatFullOfPills() async throws {
        let bot = "bub" + (env["END_SHARD"] ?? "0"), wide = screen.frame.width > 600
        for round in 0..<rounds {
            try await ctl(round % 2 == 0 ? "net/20000/60" : "net/1500/400")
            var from = lines().count
            launch(["BACKPLANE_SELECT": bot]); try await caughtUp(round == 0 ? "fresh" : "again", bot, from: from, round * 10 + 1)
            try await ctl("net/0/0")
            from = lines().count; readUp(); XCTAssertTrue(says(end: false, from: from, within: 5), "the reader is further up")
            XCUIDevice.shared.press(.home); sleep(2)
            from = lines().count; launch(["BP_VISIT_SECONDS": "3"]); try await caughtUp("cold", bot, from: from, round * 10 + 2)
            from = lines().count; readUp(); XCTAssertTrue(says(end: false, from: from, within: 5), "further up again")
            XCUIDevice.shared.press(.home); sleep(5)
            from = lines().count; app.activate(); try await caughtUp("back", bot, from: from, round * 10 + 3)
        }
        var from = lines().count
        launch(["BACKPLANE_SELECT": bot]); XCTAssertTrue(says(end: true, from: from, within: 40)); sleep(3)
        from = lines().count; readUp(); XCTAssertTrue(says(end: false, from: from, within: 5), "further up")
        XCUIDevice.shared.press(.home); sleep(2); from = lines().count; app.activate(); sleep(4)
        XCTAssertTrue(says(end: false, from: from, within: 3), "a short look elsewhere keeps the reader's place")
        if wide {   // the thread that is open, chosen in the list beside it
            launch(["BACKPLANE_SELECT": "rest"]); sleep(4)
            let spot = row("rest"); guard spot.waitForExistence(timeout: 20) else { return print("WIDE: rest is not in the list beside the thread") }
            let at = spot.frame; from = lines().count; readUp(); XCTAssertTrue(says(end: false, from: from, within: 5), "further up")
            from = lines().count; tap(CGPoint(x: at.midX, y: at.midY))
            XCTAssertTrue(says(end: true, from: from, within: 5), "the open thread, tapped in the list, shows its newest message")
        }
        report()
    }

    /// A match of Find goes to its message, far above the end, and stays on it; Latest comes back.
    @MainActor func testFindGoesToItsMessage() async throws {
        launch(["BACKPLANE_SELECT": "keys5"])
        XCTAssertTrue(says(end: true, from: 0, within: 40), "opens at its newest message"); sleep(2)
        app.buttons["data.thread.more"].tap()
        let find = app.buttons["Find in thread"]; XCTAssertTrue(find.waitForExistence(timeout: 10)); find.tap()
        let box = app.textFields["data.find.bar"]; XCTAssertTrue(box.waitForExistence(timeout: 10))
        var from = lines().count
        box.typeText("Step 7 of")
        XCTAssertTrue(says(end: false, from: from, within: 10), "Find leaves the end"); sleep(3)
        from = lines().count; sleep(4)
        let gaps = lines().dropFirst(from).compactMap { $0["now"] as? Double }
        XCTAssertGreaterThan(gaps.min() ?? 0, 1000, "at the message, far above the end"); XCTAssertEqual(gaps.min() ?? 0, gaps.max() ?? 1, accuracy: 2, "and it stays there")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Step 7 of'")).allElementsBoundByIndex.contains { $0.frame.minY > 100 && $0.frame.maxY < screen.frame.height }, "the message is on the screen")
        from = lines().count; app.descendants(matching: .any)["data.thread.bottom"].firstMatch.tap()
        XCTAssertTrue(says(end: true, from: from, within: 6), "Latest")
    }
}
#endif
