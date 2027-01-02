import XCTest

// The end of a conversation with the keyboard up: whatever comes in or goes away, the newest message rests right over the composer, never at the top of
// an empty screen and never left behind far below. Needs scripts/mobile/history-rig.sh's hub and relay, as HistoryUITests does (HISTORY_LINK, HISTORY_CTL).
#if targetEnvironment(simulator)
final class KeyboardGapUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
    /// Each test has a thread of its own, so they can run side by side against one rig.
    private var thread = ""
    private var room: CGFloat = 0   // from the newest message to the composer, as the thread opens
    private let line = "Routed the next net and checked its clearance to the pour. "

    override func setUp() async throws {
        guard env["HISTORY_LINK"] != nil, env["HISTORY_CTL"] != nil else { throw XCTSkip("Requires HISTORY_LINK and HISTORY_CTL") }
        continueAfterFailure = true
    }
    override func tearDown() async throws { if ["keys3", "keys7"].contains(thread) { try? await ctl("mode/") } }

    @discardableResult private func ctl(_ path: String) async throws -> String {
        String(decoding: try await URLSession.shared.data(from: URL(string: env["HISTORY_CTL"]! + path)!).0, as: UTF8.self)
    }
    /// Frames as the hub sends them, each some ms after the one before.
    private func play(_ steps: [(Int, [String: Any])]) async throws {
        let d = try JSONSerialization.data(withJSONObject: steps.map { [$0.0, $0.1] as [Any] })
        try await ctl("play?" + String(decoding: d, as: UTF8.self).addingPercentEncoding(withAllowedCharacters: .alphanumerics)!)
    }
    private func entry(_ id: String, _ text: String, kind: String = "assistant", _ more: [String: Any] = [:]) -> [String: Any] {
        ["t": "d", "k": "entry", "thread": thread, "entry": ["id": id, "kind": kind, "text": text, "at": 1_790_000_000_000].merging(more) { $1 }]
    }
    private func gone(_ id: String) -> [String: Any] { ["t": "d", "k": "entry.removed", "thread": thread, "id": id] }
    private func state(_ s: String, memory: Bool) -> [String: Any] {
        var t: [String: Any] = ["id": thread, "project": "p1", "title": "Keyboard", "state": s, "provider": "claude", "chip": "claude / opus / high", "status": s == "working" ? s : "finished"]
        if memory { t["memory"] = ["done": 99, "total": 100, "state": "behind", "line": "memory: 99% written", "status": "2 messages behind"]; t["ctxPct"] = 9 }
        return ["t": "d", "k": "thread", "thread": t]
    }
    private func tall(_ n: Int) -> String { (0..<n).map { _ in line }.joined(separator: "\n\n") }
    /// A turn: working, tool calls, a reply in pieces, the whole of it, finished with the memory and context bars in the composer.
    private func turn(_ n: String, lines: Int, after ms: Int = 0, gap: Int = 40) -> [(Int, [String: Any])] {
        var s = [(ms, state("working", memory: false))]
        for i in 0..<3 { s.append((gap, entry("tool-\(n)-\(i)", "kicad-cli pcb drc", kind: "tool", ["tool": ["name": "Bash"]]))) }
        s.append((gap, entry("live:\(n)", "Start", ["live": true])))
        for _ in 0..<lines { s.append((gap, ["t": "d", "k": "text", "thread": thread, "entry": "live:\(n)", "append": line])) }
        s.append((gap, entry("final-\(n)", tall(lines) + " Ending \(n).", ["replaces": "live:\(n)"])))
        s.append((gap, state("idle", memory: true)))
        return s
    }

    private var box: XCUIElement { app.textViews["thread.composer"] }
    @MainActor private func open(_ t: String, _ more: [String: String] = [:], text: String? = nil, draft: String = "") {
        thread = t
        app.terminate()
        app.launchEnvironment = ["BACKPLANE_LINK": env["HISTORY_LINK"]!, "BACKPLANE_LINK_KEEP": "1", "BACKPLANE_SELECT": t].merging(more) { $1 }
        if env["HISTORY_SCROLL17"] == "1" { app.launchEnvironment["BACKPLANE_SCROLL17"] = "1" }   // the scrolling code iOS 17 runs
        app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999", "-data.drafts", draft.isEmpty ? "{}" : "{\(t) = \"\(draft)\";}"]
        if let text { app.launchArguments += ["-UIPreferredContentSizeCategoryName", text] }
        app.launch()
        XCTAssertTrue(box.waitForExistence(timeout: 25), "\(t) did not open")
    }
    /// From the bottom of the text that holds `last` to the top of the composer.
    @MainActor private func gap(_ last: String) throws -> CGFloat { try XCTUnwrap(gapIfThere(last), "no composer, or no \(last)") }
    @MainActor private func gapIfThere(_ last: String) throws -> CGFloat? {
        var end: CGFloat?, top: CGFloat?
        func walk(_ e: XCUIElementSnapshot) {
            if e.identifier == "thread.composer" { top = e.frame.minY }
            if e.children.isEmpty, e.label.contains(last) { end = max(end ?? e.frame.maxY, e.frame.maxY) }
            e.children.forEach(walk)
        }
        walk(try app.snapshot())
        guard let top, let end else { return nil }
        return top - end
    }
    /// The thread's page is in and the list at rest. The page may take its time (a busy machine: the hub once stood still for 13 s); what is measured is what follows.
    @MainActor private func settled() throws {
        for _ in 0..<60 where try gapIfThere("Step 60 ") == nil { usleep(500_000) }
        sleep(2); room = try gap("Step 60 ")
    }
    @MainActor private func atRest(_ last: String, _ what: String) throws {
        let g = try gap(last)
        print("GAP \(thread) \(what): \(g)")
        if let dir = env["HISTORY_SHOTS"] { try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(thread)-\(what).png")) }
        XCTAssertEqual(g, room, accuracy: 2, "\(what): \(g > room ? "an empty screen under the newest message" : "the newest message is out of sight")")
    }
    private var jump: XCUIElement { app.buttons["data.thread.bottom"] }
    /// Into the box, and the keyboard is there: the composer went up with it.
    @MainActor private func type() {
        let y = box.frame.minY; box.tap()
        for _ in 0..<50 where box.frame.minY > y - 150 { usleep(100_000) }
        XCTAssertLessThan(box.frame.minY, y - 150, "the keyboard did not come up")
    }
    private let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    @MainActor private func pull(_ from: CGFloat, _ to: CGFloat, _ v: CGFloat, hold: TimeInterval = 0) {
        func at(_ y: CGFloat) -> XCUICoordinate { screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: y)) }
        at(from).press(forDuration: 0.02, thenDragTo: at(to), withVelocity: XCUIGestureVelocity(v), thenHoldForDuration: hold)
    }

    /// The same pull works over the empty room and over a full history, without sending or clearing the draft.
    @MainActor func testPullDownInRoomKeepsDraft() async throws {
        for id in ["r1", "r2"] {
            app.terminate()
            app.launchEnvironment = ["BACKPLANE_LINK": env["HISTORY_LINK"]!, "BACKPLANE_LINK_KEEP": "1", "BACKPLANE_OPEN_URL": "backplane://room/\(id)"]
            if env["HISTORY_SCROLL17"] == "1" { app.launchEnvironment["BACKPLANE_SCROLL17"] = "1" }
            app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999", "-data.drafts", "{}"]
            app.launch()
            let composer = app.descendants(matching: .any).matching(identifier: "data.room.composer").firstMatch
            XCTAssertTrue(composer.waitForExistence(timeout: 25), "\(id) did not open")
            if id == "r2" {
                let last = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Room message 40'")).firstMatch
                XCTAssertTrue(last.waitForExistence(timeout: 10))
            }
            let restingY = composer.frame.minY
            composer.tap()
            let keyboard = app.keyboards.firstMatch
            XCTAssertTrue(keyboard.waitForExistence(timeout: 5), "keyboard did not appear in \(id)")
            for _ in 0..<20 {
                if composer.frame.minY < restingY - 150 { break }
                usleep(100_000)
            }
            XCTAssertLessThan(composer.frame.minY, restingY - 150, "composer did not rise with keyboard in \(id)")
            app.typeText("12345")
            pull(0.3, 0.92, 900)
            XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5), "keyboard stayed up in \(id)")
            for _ in 0..<20 {
                if composer.frame.minY > restingY - 20 { break }
                usleep(100_000)
            }
            XCTAssertGreaterThan(composer.frame.minY, restingY - 20, "composer did not return after keyboard dismissed in \(id)")
            XCTAssertEqual(composer.value as? String, "12345")
            let sent = app.descendants(matching: .any).matching(identifier: "data.room.post")
                .descendants(matching: .staticText).matching(NSPredicate(format: "label CONTAINS '12345'")).firstMatch
            XCTAssertFalse(sent.exists, "pulling down sent the draft in \(id)")
        }
    }

    /// Issue 3356: the next message is typed while a post waits for the hub's answer. A refusal keeps both, Retry sends the first, and its late
    /// answer leaves the correction in the field.
    @MainActor func testTypingWhileARoomPostIsOnItsWay() async throws {
        app.terminate()
        app.launchEnvironment = ["BACKPLANE_LINK": env["HISTORY_LINK"]!, "BACKPLANE_LINK_KEEP": "1", "BACKPLANE_OPEN_URL": "backplane://room/r1"]
        app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999", "-data.drafts", "{}"]
        app.launch()
        let composer = app.descendants(matching: .any).matching(identifier: "data.room.composer").firstMatch
        XCTAssertTrue(composer.waitForExistence(timeout: 25), "the room did not open")
        let post = app.buttons["data.room.post"].firstMatch, retry = app.buttons["data.room.retry"].firstMatch
        let sending = app.descendants(matching: .any).matching(identifier: "data.room.sending").firstMatch
        composer.tap(); app.typeText("11111")
        do {
            try await ctl("mode/hold-post")
            post.tap()
            XCTAssertTrue(sending.waitForExistence(timeout: 5), "the post on its way is not shown")
            app.typeText("22222") // without another tap: the field kept the keyboard
            XCTAssertEqual(composer.value as? String, "22222")
            XCTAssertFalse(post.isEnabled, "a second post while one is on its way")
            try await ctl("mode/fail-post")
            XCTAssertTrue(retry.waitForExistence(timeout: 10), "a refused post offers no Retry")
            XCTAssertEqual(composer.value as? String, "22222", "the refusal took the correction")
            try await ctl("mode/hold-post")
            retry.tap(); app.typeText("3")
            try await ctl("mode/")
        } catch { try? await ctl("mode/"); throw error }
        XCTAssertTrue(sending.waitForNonExistence(timeout: 10), "Retry did not send it")
        XCTAssertEqual(composer.value as? String, "222223", "the late answer took the correction")
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label CONTAINS '11111'")).firstMatch.waitForExistence(timeout: 10), "the post is not in the room")
        XCTAssertTrue(post.isEnabled)
    }

    /// The keyboard up, turns short and long; messages that go away; the composer growing and shrinking.
    @MainActor func testRepliesWithTheKeyboardUp() async throws {
        open("keys1"); try settled(); XCTAssertEqual(room, 57, accuracy: 12)
        type(); sleep(1); try atRest("Step 60 ", "keyboard")
        for (n, l) in [("short", 1), ("long", 12)] { try await play(turn(n, lines: l)); usleep(1_800_000); try atRest("Ending \(n).", n) }
        for g in [0, 60] {
            try await play([(0, entry("tall\(g)", tall(8))), (300, gone("tall\(g)")), (g, entry("after\(g)", "Ending gone\(g)."))]); usleep(1_300_000)
            try atRest("Ending gone\(g).", "gone\(g)")
            try await play([(0, entry("swap\(g)", tall(8))), (300, entry("swap\(g)", "Ending swap\(g).")), (g, state("working", memory: false)), (g, state("idle", memory: true))]); usleep(1_300_000)
            try atRest("Ending swap\(g).", "swap\(g)")
        }
    }

    /// Opened again and tapped at once, with a turn that ends as the keyboard comes up. (The second opening, from what the phone kept, once stayed
    /// thirty messages above the end: the room changing around the first rows was taken for the reader leaving.)
    @MainActor func testAReplyAsTheKeyboardRises() async throws {
        open("keys2"); try settled()
        for (i, ms) in [0, 200, 500, 900].enumerated() {
            open("keys2"); try await play(turn("rise\(i)", lines: 6, after: ms, gap: 20)); type(); usleep(2_500_000)
            try atRest("Ending rise\(i).", "rise\(i)")
        }
    }

    /// A reader just above the end, an older page on its way: it lands in the same layout that takes a tall message from the end. The list went as far
    /// down as the page was tall, past its new end, and stayed: the last message at the top edge over an empty screen.
    @MainActor func testAPageLandsAsTheEndComesNearer() async throws {
        open("keys3", ["BACKPLANE_PAGE_DROPS": "tall"]); try settled()
        try await play([(0, entry("last", "Ending page.")), (50, entry("tall", tall(9)))]); sleep(1)
        try await ctl("mode/hold:keys3")
        func asked() async throws -> Int { try await ctl("pages").split(separator: "\n").filter { $0.hasPrefix("keys3 ") }.count }   // (the rig may have served an earlier run)
        let before = try await asked()
        for _ in 0..<12 where try await asked() == before { pull(0.25, 0.85, 6000) }
        let now = try await asked(); XCTAssertGreaterThan(now, before, "an older page is on its way")
        jump.tap(); sleep(1); type(); sleep(1); pull(0.25, 0.44, 300, hold: 0.3); usleep(500_000)
        XCTAssertTrue(jump.exists, "the reader is above the end"); XCTAssertLessThan(try gap("checked its clearance to the pour."), 0, "of a tall message")
        try await ctl("mode/"); sleep(2)
        try atRest("Ending page.", "page")
    }

    /// The messages on screen, by number.
    @MainActor private func steps() throws -> Set<Int> {
        var on: Set<Int> = []; let top = app.frame.height * 0.15, bottom = box.frame.minY
        func walk(_ e: XCUIElementSnapshot) {
            if e.children.isEmpty, e.frame.maxY > top, e.frame.minY < bottom, e.label.hasPrefix("Step "), let n = Int(e.label.dropFirst(5).prefix { $0.isNumber }) { on.insert(n) }
            e.children.forEach(walk)
        }
        walk(try app.snapshot()); return on
    }
    /// A long run opened by a reader at the end: wherever the list rests, it is at its newest message or offers the way there; and then the next reply
    /// is followed or not, as that says.
    @MainActor func testAnOpenedRunLeavesNoOneStranded() async throws {
        open("keys5"); try settled()
        try await play((0..<30).map { (5, entry("run\($0)", "kicad-cli pcb drc board\($0)", kind: "tool", ["tool": ["name": "Bash"]])) } + [(20, entry("tail", "Ending run."))]); sleep(1)
        type(); sleep(1); try atRest("Ending run.", "run")
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'tool calls'")).firstMatch.tap(); sleep(1)
        let g = try gap("Ending run."); print("GAP keys5 opened: \(g) jump \(jump.exists)")
        XCTAssertTrue(abs(g - room) <= 2 || (g < room && jump.exists), "\(g) from the end, and no way there")
        let above = jump.exists
        try await play(turn("next", lines: 5)); usleep(1_800_000)
        if above { XCTAssertTrue(jump.exists, "a reader above the end stays there"); XCTAssertLessThan(try gap("Ending next."), 0); jump.tap(); sleep(1) }
        try atRest("Ending next.", "next")
    }

    /// A tap on the status bar goes to the top in the middle of a reply, and its next words do not take the reader back. (One in five taps is lost at
    /// this pace, two in five before: SwiftUI holds the list to a scroll of ours made just ahead of the tap. So it is tapped again.)
    @MainActor func testTheStatusBarInAReply() async throws {
        open("keys6"); try settled()
        try await play(turn("bar", lines: 400, gap: 50)); sleep(1)
        for i in 0..<2 {
            for _ in 0..<6 where !jump.exists { screen.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.025)).tap(); usleep(700_000) }
            sleep(1); XCTAssertTrue(jump.exists, "taken back \(i)"); XCTAssertFalse(try steps().contains(60), "\(i)")
            if i == 0 { jump.tap(); sleep(1); XCTAssertFalse(jump.exists, "followed again") }
        }
        for _ in 0..<30 where try gapIfThere("Ending bar.") == nil { sleep(1) }
        sleep(1); XCTAssertTrue(jump.exists, "taken back at the end"); XCTAssertLessThan(try gap("Ending bar."), 0)
        jump.tap(); sleep(1); try atRest("Ending bar.", "bar")
    }

    /// The same tap in a thread opened from what the phone kept, its page still on the way: neither the opening, nor a reply, nor the page takes the reader back.
    @MainActor func testTheStatusBarWhileThePageIsOnItsWay() async throws {
        open("keys7"); try settled(); XCUIDevice.shared.press(.home); sleep(2)
        try await ctl("mode/open:keys7"); open("keys7")
        for _ in 0..<6 where !jump.exists { screen.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.025)).tap(); usleep(700_000) }
        func atTop(_ what: String) throws { XCTAssertTrue(jump.exists, "taken back: \(what)"); XCTAssertFalse(try steps().contains(60), what) }
        sleep(1); try atTop("the opening")
        try await play(turn("held", lines: 5)); usleep(1_800_000)
        XCTAssertLessThan(try gap("Ending held."), 0); try atTop("a reply")
        try await ctl("mode/"); sleep(3); try atTop("the page")
    }

    /// Left part-way up and opened again: at its newest message. Gone up once more, a reply and the keyboard leave the reader there; back down at the end, it is followed again.
    @MainActor func testOpenedPartWayUp() async throws {
        open("keys4"); try settled()
        pull(0.3, 0.75, 1500, hold: 0.2); pull(0.3, 0.75, 1500, hold: 0.2); sleep(1)
        let left = try steps(); XCTAssertFalse(left.isEmpty || left.contains(60), "\(left)")
        XCUIDevice.shared.press(.home); sleep(2)
        open("keys4"); sleep(3)
        XCTAssertTrue(try steps().contains(60), "opened at its newest message, not where it was left"); try atRest("Step 60 ", "opened again")
        pull(0.3, 0.75, 1500, hold: 0.2); pull(0.3, 0.75, 1500, hold: 0.2); sleep(1)
        let back = try steps(); XCTAssertFalse(back.isEmpty || back.contains(60), "\(back)")
        try await play(turn("up", lines: 5)); type(); sleep(1)
        XCTAssertFalse(try steps().isDisjoint(with: back), "a reader above the end stays there"); XCTAssertLessThan(try gap("Ending up."), 0)
        XCTAssertTrue(jump.exists)
        jump.tap(); sleep(1); try atRest("Ending up.", "jumped")
        try await play(turn("down", lines: 7)); usleep(1_800_000); try atRest("Ending down.", "down")
        try await play([(0, entry("tall", tall(8))), (300, gone("tall")), (50, state("idle", memory: false))]); usleep(1_300_000); try atRest("Ending down.", "shrunk")
    }

    // MARK: the whole page over the keyboard. The composer, a panel and a long draft once took more than there was: the title went off the top, Send
    // under the keyboard, and no chat was left between them.

    private func reply(_ method: String, _ result: Any?) async throws {
        let d = try result.map { String(decoding: try JSONSerialization.data(withJSONObject: $0), as: UTF8.self).addingPercentEncoding(withAllowedCharacters: .alphanumerics)! } ?? ""
        try await ctl("reply/\(method)/\(thread)/\(d)")
    }
    /// Open before hello, then deliver features without sending a secret notification.
    @MainActor func testSecretOpensAfterHello() async throws {
        app.terminate()
        thread = "keys7"
        try await ctl("mode/hold-hello")
        try await reply("secret.asks", ["asks": [["name": "quote-key", "purpose": "Check a quote"]]])
        let before = Int(try await ctl("secret-reads/keys7"))
        open("keys7")
        let field = element("thread.secret.value")
        XCTAssertFalse(field.exists)
        let held = Int(try await ctl("secret-reads/keys7"))
        XCTAssertEqual(held, before)
        try await ctl("mode/")
        XCTAssertTrue(field.waitForExistence(timeout: 20), "hello should reveal the pending request")
        // Updating the thread on the same connection must not start another fetch.
        try await play([(0, state("working", memory: false))])
        try await Task.sleep(for: .seconds(1))
        let after = Int(try await ctl("secret-reads/keys7"))
        XCTAssertEqual(after, (before ?? -2) + 1)
        try await reply("secret.asks", nil)
    }

    @MainActor func testSecretReconnects() async throws {
        thread = "keys7"
        let pending = ["asks": [["name": "quote-key", "purpose": "Check a quote"]]]
        let empty = ["asks": [[String: String]]()]
        try await reply("secret.asks", empty)
        open("keys7")
        try settled()
        let field = element("thread.secret.value"), save = element("thread.secret.save")
        XCTAssertFalse(field.exists)
        // Change the answer only while disconnected. No secret notification is sent.
        try await ctl("mode/cut")
        try await Task.sleep(for: .milliseconds(600))
        try await reply("secret.asks", pending)
        try await ctl("mode/")
        XCTAssertTrue(field.waitForExistence(timeout: 20))
        field.tap()
        app.typeText("7")
        XCTAssertTrue(save.isEnabled)
        let before = Int(try await ctl("secret-reads/keys7"))
        try await ctl("mode/cut")
        try await Task.sleep(for: .milliseconds(600))
        try await ctl("mode/fail-secret-once")
        let expected = (before ?? -3) + 2
        for _ in 0..<40 {
            if Int(try await ctl("secret-reads/keys7")) == expected { break }
            try await Task.sleep(for: .milliseconds(500))
        }
        try await Task.sleep(for: .seconds(1))
        let after = Int(try await ctl("secret-reads/keys7"))
        XCTAssertEqual(after, expected, "one failed read and one retry")
        XCTAssertTrue(save.isEnabled, "reconnect lost the typed secret")
        app.typeText(XCUIKeyboardKey.delete.rawValue) // without another tap
        XCTAssertFalse(save.isEnabled, "the secure field lost focus")
        try await ctl("mode/cut")
        try await Task.sleep(for: .milliseconds(600))
        try await reply("secret.asks", empty)
        try await ctl("mode/")
        XCTAssertTrue(field.waitForNonExistence(timeout: 20), "answered elsewhere")
        try await reply("secret.asks", nil)
    }

    private var longDraft: String { "The dictation is fine, but the panel over the box takes the whole page while I type. Let us fold it to a line for now, and keep the conversation in sight. Then look at the title, which goes off the top, and at Send. " }
    private func work(_ n: Int) -> [String: Any] {
        ["t": "d", "k": "work", "thread": thread, "subs": ["word": "\(n) at work", "live": n, "rows": (0..<n).map { ["title": "watch: clearance check \($0) every 5 minutes (all boards)", "kind": "watch", "state": "watching", "doing": "", "act": "stop", "value": "w\($0)", "label": "Stop"] }]]
    }
    private func working(plan: Bool = false) -> [String: Any] {
        var t: [String: Any] = ["id": thread, "project": "p1", "title": "Keyboard", "state": "working", "provider": "claude", "chip": "claude / opus / high", "status": "working", "ctxPct": 72]
        if plan { t["planMode"] = ["phase": "armed", "interaction": "plan", "once": false, "scope": "always", "label": "Plan", "pending": false, "executing": false] }
        return ["t": "d", "k": "thread", "thread": t]
    }
    private var queue: [String: Any] {
        ["more": "", "rows": (1...3).map { ["msg": "q\($0)", "tag": "Queued", "text": "Then check the silkscreen of board \($0), and the fab notes with it", "buttons": [["label": "Steer", "action": "q-steer", "value": "q\($0)"], ["label": "Edit", "action": "q-edit", "value": "q\($0)"], ["label": "Remove", "action": "q-remove", "value": "q\($0)"]]] }]
    }

    /// What is on screen: the title, the chat, the composer with its buttons, and the keyboard with the bar of words over its keys.
    private struct Page: Equatable { var title = CGRect.zero, chat = CGRect.zero, composer = CGRect.zero, send = CGRect.zero, plus = CGRect.zero, field = CGRect.zero, keys: CGFloat = 0, full = CGRect.zero }
    @MainActor private func page() throws -> Page {
        var p = Page(), bars: [CGRect] = []; p.full = app.frame; p.keys = p.full.maxY
        func walk(_ e: XCUIElementSnapshot) {
            switch e.identifier {
            case "data.thread.title": p.title = e.frame
            case "gate.chat": p.chat = e.frame
            case "gate.composer": p.composer = e.frame
            case "thread.send": p.send = e.frame
            case "data.attach": p.plus = e.frame
            case "thread.composer": p.field = e.frame
            default: break
            }
            // (on its side a phone may name the keyboard's frame as if it stood upright: how high it is, is its width then)
            if e.elementType == .keyboard, p.full.width > p.full.height, e.frame.height > e.frame.width { p.keys = min(p.keys, p.full.maxY - e.frame.width) }
            else if e.frame.width > p.full.width / 2, e.frame.minY < p.full.maxY - 20 {
                if e.elementType == .keyboard { p.keys = min(p.keys, e.frame.minY) } else if ["SystemInputAssistantView", "TypingPredictionView"].contains(e.identifier) { bars.append(e.frame) }
            }
            e.children.forEach(walk)
        }
        walk(try app.snapshot())
        // (its own bar only: on its side the system also names one at a place where none is drawn)
        for b in bars where b.minY < p.keys && abs(b.maxY - p.keys) < 12 { p.keys = b.minY }
        return p
    }
    /// Head, chat and composer whole and over one another. `least`: the chat's share of the height over the keyboard.
    @MainActor @discardableResult private func whole(_ what: String, least: CGFloat = 0.2, keys: Bool = true, slack: CGFloat = 0.5) throws -> CGFloat {
        // at rest: a keyboard on its way, or a busy machine, is not what is measured
        var last = try page()
        for _ in 0..<12 { usleep(400_000); let now = try page(); if now == last, !keys || now.keys < now.full.maxY - 100 { break }; last = now }
        // (lying on its side a screen has no title over the keyboard, by choice: DataThreadView.ownBar)
        let p = last, title = !keys || p.full.height > p.full.width, over = p.keys - p.full.minY, share = p.chat.height / max(1, over)
        print("ROOM \(Int(p.full.width))x\(Int(p.full.height)) \(what): chat \(Int(p.chat.height)) of \(Int(over)) = \(Int((share * 100).rounded()))% title \(p.title) composer \(p.composer) keys \(p.keys)")
        if let dir = env["HISTORY_SHOTS"] {
            for (i, screen) in XCUIScreen.screens.enumerated() { // (a Duo has two)
                try? screen.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(Int(p.full.width))x\(Int(p.full.height))-\(what.replacingOccurrences(of: " ", with: "-"))\(i == 0 ? "" : "-screen\(i)").png"))
            }
        }
        if keys { XCTAssertLessThan(p.keys, p.full.maxY - 100, "\(what): no keyboard on screen") } else { XCTAssertEqual(p.keys, p.full.maxY, "\(what): a keyboard on screen") }
        for (name, r) in [("the composer", p.composer), ("Send", p.send), ("+", p.plus), ("the draft", p.field)] {
            XCTAssertGreaterThanOrEqual(r.height, 20, "\(what): \(name) is not there"); XCTAssertLessThanOrEqual(r.maxY, p.keys + slack, "\(what): \(name) is under the keyboard")
        }
        if title {
            XCTAssertGreaterThanOrEqual(p.title.height, 12, "\(what): no title"); XCTAssertGreaterThanOrEqual(p.title.minY, p.full.minY, "\(what): the title is off the top")
            XCTAssertLessThanOrEqual(p.title.maxY, p.chat.minY + 0.5, "\(what): the title is over the chat")
        }
        XCTAssertLessThanOrEqual(p.chat.maxY, p.composer.minY + 0.5, "\(what): the chat is under the composer")
        XCTAssertGreaterThanOrEqual(share, least, "\(what): hardly any chat")
        return share
    }
    @MainActor private func element(_ id: String) -> XCUIElement { app.descendants(matching: .any).matching(identifier: id).firstMatch }

    /// An agent at work, a long draft, a second field over the box, messages that wait, a plan and an approval.
    @MainActor func testTheWholePageOverTheKeyboard() async throws {
        thread = "keys8"; try await reply("thread.queue", nil); try await reply("secret.asks", nil)
        open("keys8"); try settled()
        try await play([(0, working()), (50, work(1))]); sleep(1)
        try whole("keyboard down", keys: false); room = try gap("Step 60 ") // (with the row that says it works)
        type(); try whole("one line", least: app.frame.width < 500 && app.frame.height > 600 ? 0.6 : 0.5)
        try atRest("Step 60 ", "folded")
        app.typeText(longDraft); try whole("long draft", least: 0.3)
        // what is going on has one line over the box, and it stays in reach over the keyboard
        let line = element("conversation.line"); XCTAssertTrue(line.waitForExistence(timeout: 10), "no line for the work"); XCTAssertTrue(line.isHittable, "the line for the work is out of sight")
        // (its frame is what takes a press, 44 pt: 4 pt more than is drawn on either side)
        XCTAssertLessThan(line.frame.midY, element("gate.composer").frame.minY - 8, "the line is under the box")
        // the button that opens the whole draft stands beside the words, not on them
        let full = element("data.composer.expand"); XCTAssertTrue(full.exists, "no way to the whole draft")
        XCTAssertLessThanOrEqual(box.frame.maxX, full.frame.midX - 8, "the button is on the draft's words")
        // a second field over the box, and the focus there and back
        try await reply("secret.asks", ["asks": [["name": "fab-api-key", "purpose": "To ask the fab for a price"]]])
        try await play([(0, work(6)), (0, ["t": "d", "k": "secret", "thread": thread])])
        let other = element("thread.secret.value"); XCTAssertTrue(other.waitForExistence(timeout: 15), "no second field"); try whole("a field over the box")
        other.tap(); app.typeText("abc"); XCTAssertTrue(other.isHittable, "the field being typed in is out of sight"); try whole("typing in the other field")
        box.tap(); app.typeText("And this. "); try whole("back in the box")
        // what waits, a plan and an approval, on top of it
        try await reply("thread.queue", queue)
        try await play([(0, ["t": "d", "k": "queue", "thread": thread]), (50, working(plan: true)), (50, entry("ask:a1", "", kind: "ask", ["ask": ["id": "a1", "state": "open", "kind": "approval", "head": "Approval", "question": "Run kicad-cli pcb export gerbers on the main board?", "options": [["id": "yes", "label": "Allow"], ["id": "no", "label": "Deny"]]]]))]); sleep(1)
        try whole("queue plan and approval")
        // the other keyboard, as tall or taller
        let emoji = app.keyboards.buttons.matching(NSPredicate(format: "label CONTAINS[c] 'emoji'")).firstMatch
        if emoji.exists, emoji.isHittable { emoji.tap(); sleep(1); try whole("emoji keyboard") }
        try await reply("secret.asks", nil); try await reply("thread.queue", nil)
    }

    /// Dictation writes the draft over the keyboard and ends: its strip comes and goes, and the page stays whole.
    @MainActor func testDictationEndsOverTheKeyboard() async throws {
        open("keys8"); try settled(); try await play([(0, working()), (50, work(1))]); type()
        func voice(_ on: Bool, _ note: String = "") -> [String: Any] { ["t": "voice", "ev": "view", "thread": thread, "view": ["on": on, "status": on ? "Listening" : "", "stop": "Stop", "note": note]] }
        try await play([(0, voice(true)), (100, ["t": "voice", "ev": "draft", "thread": thread, "text": longDraft])]); sleep(1); try whole("dictating")
        try await play([(0, voice(false, "Nothing was heard for a while, so dictation ended."))]); sleep(1); try whole("dictation ended")
        try await play([(0, voice(false))]); sleep(1); try whole("dictation gone", least: 0.3)
    }

    /// Turned on its side and back while typing.
    @MainActor func testTurnedWhileTyping() async throws {
        defer { XCUIDevice.shared.orientation = .portrait }
        open("keys8"); try settled(); try await play([(0, working()), (50, work(1))]); type(); app.typeText(longDraft)
        XCUIDevice.shared.orientation = .landscapeLeft; sleep(2); try whole("on its side", least: 0.15)
        XCUIDevice.shared.orientation = .portrait; sleep(2); try whole("upright again", least: 0.3, slack: 2) // (the system says its keyboard is 2 pt lower after a turn: the row's own padding)
    }

    @MainActor func testTheLargestText() async throws {
        open("keys8", text: "UICTContentSizeCategoryAccessibilityXXXL"); sleep(4)
        try await play([(0, working()), (50, work(3))]); sleep(1); box.tap(); sleep(2); app.typeText(longDraft); try whole("largest text", least: 0.15)
    }

    /// A long draft and no keyboard on screen: how a page with a hardware keyboard stands (only a keyboard on screen folds a panel or moves the composer).
    @MainActor func testALongDraftWithNoKeyboardOnScreen() async throws {
        open("keys8", draft: longDraft + longDraft); try settled(); try await play([(0, working(plan: true)), (50, work(6))]); sleep(1)
        XCTAssertEqual(box.value as? String, longDraft + longDraft); XCTAssertFalse(app.keyboards.firstMatch.exists); try whole("no keyboard", keys: false)
    }
}
#endif
