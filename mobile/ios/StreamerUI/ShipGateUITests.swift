import XCTest

#if targetEnvironment(simulator)
final class ShipGateUITests: XCTestCase {
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")

    @MainActor private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    @MainActor private func open(_ environment: [String: String]) {
        continueAfterFailure = false
        app.terminate()
        app.launchEnvironment = environment
        app.launchArguments = ["-AppleLanguages", "(en)", "-BackplaneLang", "en"]
        app.launch()
    }

    @MainActor private func layout(_ frame: CGRect) {
        let field = element("thread.composer")
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        func inside(_ id: String, above bottom: CGFloat? = nil) {
            let item = element(id)
            XCTAssertTrue(item.waitForExistence(timeout: 5), id)
            let box = item.frame
            XCTAssertGreaterThan(box.width, 0, id)
            XCTAssertGreaterThan(box.height, 0, id)
            if let bottom {
                XCTAssertGreaterThanOrEqual(box.minY, frame.minY - 0.5, id)
                XCTAssertLessThanOrEqual(box.maxY, bottom + 0.5, id)
            }
            XCTAssertGreaterThanOrEqual(box.minX, frame.minX - 0.5, id)
            XCTAssertLessThanOrEqual(box.maxX, frame.maxX + 0.5, id)
        }
        inside("data.entry.launched")
        for id in ["gate.composer", "thread.composer", "data.attach", "thread.send"] { inside(id, above: frame.maxY) }
        field.tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 6), "Software keyboard required")
        XCTAssertLessThanOrEqual(element("gate.composer").frame.height, 56, "Collapse when the keyboard opens")
        app.typeText("A")
        XCTAssertEqual(field.value as? String, "A")
        // Duo can report an offscreen keyboard during the transition. Require
        // a software keyboard covering the test viewport before checking the row.
        let deadline = Date().addingTimeInterval(6)
        var keyboard = CGRect.zero
        repeat {
            let frames = app.keyboards.allElementsBoundByIndex.map(\.frame)
            if let visible = frames.first(where: { frame.intersection($0).height >= 120 }) {
                keyboard = visible
                break
            }
            Thread.sleep(forTimeInterval: 0.25)
        } while Date() < deadline
        XCTAssertFalse(keyboard.isEmpty, "No keyboard inside \(frame)")
        print("Layout frame \(frame) keyboard \(keyboard) composer \(element("gate.composer").frame)")
        inside("data.entry.launched")
        for id in ["gate.composer", "thread.composer", "data.attach", "thread.send"] { inside(id, above: keyboard.minY) }
        XCTAssertLessThanOrEqual(element("gate.composer").frame.height, 56, "Only a single row fits")
        for id in ["data.attach", "thread.send"] {
            XCTAssertEqual(element(id).frame.midY, field.frame.midY, accuracy: 6, id)
            XCTAssertTrue(element(id).isHittable, id)
        }
        XCTAssertFalse(element("data.thread.memory").exists)
        app.typeText(XCUIKeyboardKey.delete.rawValue)
    }

    @MainActor func testPhone() {
        open(["BP_GATE_SCENE": "width"])
        XCTAssertTrue(element("thread.composer").waitForExistence(timeout: 10))
        layout(app.frame)
    }

    // One large canvas holds each exact Duo viewport, independent of the host's hinge state.
    @MainActor func testDuoFrames() {
        for (width, height) in [(466, 678), (626, 890), (890, 626)] {
            open(["BACKPLANE_DUO_FRAME": "\(width)x\(height)", "BP_GATE_SCENE": "width"])
            let box = CGRect(x: app.frame.minX + 40, y: app.frame.maxY - CGFloat(height), width: CGFloat(width), height: CGFloat(height))
            XCTAssertTrue(app.frame.contains(box))
            layout(box)
        }
    }

    @MainActor func testLatestDuringFling() {
        open(["BP_GATE_SCENE": "scroll"])
        let end = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Message 60 '")).firstMatch
        XCTAssertTrue(end.waitForExistence(timeout: 10))
        let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        func point(_ y: CGFloat) -> XCUICoordinate { screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: y)) }
        point(0.3).press(forDuration: 0.05, thenDragTo: point(0.65), withVelocity: .slow, thenHoldForDuration: 0.3)
        let latest = element("data.thread.bottom")
        XCTAssertTrue(latest.waitForExistence(timeout: 5))
        latest.tap()
        XCTAssertTrue(latest.waitForNonExistence(timeout: 3))
        XCTAssertTrue(end.isHittable)
        XCTAssertFalse(element("gate.interrupted").exists)
        // FlingActivation triggers the same button during UIKit deceleration.
        point(0.25).press(forDuration: 0.02, thenDragTo: point(0.7), withVelocity: XCUIGestureVelocity(3200), thenHoldForDuration: 0)
        XCTAssertTrue(element("gate.interrupted").waitForExistence(timeout: 3), "Tap must stop an active fling at the bottom synchronously")
        XCTAssertTrue(latest.waitForNonExistence(timeout: 3))
        XCTAssertTrue(end.isHittable)
        XCTAssertLessThanOrEqual(end.frame.maxY, element("gate.composer").frame.minY + 1)
    }

    /// Fifty openings of long threads whose agents are writing, every second one left while its reader was further up: each shows its newest message from
    /// its first half second on. Needs no hub; OpenAtEndUITests takes every real way in.
    @MainActor func testOpensAtEnd() throws {
        let screen = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        func gaps(_ log: String) throws -> [Int: [Double: Double]] {
            var out: [Int: [Double: Double]] = [:]
            for line in (try? String(contentsOfFile: log, encoding: .utf8))?.split(separator: "\n") ?? [] {
                guard let o = try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any], let n = o["open"] as? Int, let t = o["t"] as? Double else { continue }
                out[n, default: [:]][t] = o["gap"] as? Double
            }
            return out
        }
        func check(_ log: String, _ n: Int) throws {
            let end = Date().addingTimeInterval(15)
            while try gaps(log)[n]?[1] == nil, Date() < end { usleep(100_000) }
            let g = try gaps(log)[n] ?? [:]
            for t in [0.5, 1] { XCTAssertLessThanOrEqual(abs(g[t] ?? .infinity), 8, "opening \(n), \(t) s: \(g)") }
        }
        // eight by hand, every second one left while its reader is further up
        var log = NSTemporaryDirectory() + "open-\(UUID().uuidString).jsonl"
        open(["BP_GATE_SCENE": "open", "BP_END_LOG": log])
        let next = element("gate.next")
        XCTAssertTrue(next.waitForExistence(timeout: 15))
        for n in 1...8 {
            try check(log, n)
            if n % 2 == 0 {
                screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).press(forDuration: 0.02, thenDragTo: screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6)), withVelocity: .fast, thenHoldForDuration: 0)
            }
            if n < 8 { next.tap() }
        }
        // and 42 that the app opens one after the other (a tap of a test takes longer than an opening)
        log = NSTemporaryDirectory() + "open-\(UUID().uuidString).jsonl"
        open(["BP_GATE_SCENE": "open", "BP_END_LOG": log, "BP_GATE_TURNS": "41"])
        for n in 1...42 { try check(log, n) }
    }

    @MainActor func testRoomResume() {
        open(["BP_GATE_SCENE": "room"])
        let post = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Saved reply'")).firstMatch
        XCTAssertTrue(post.waitForExistence(timeout: 10))
        let image = element("reply.image")
        XCTAssertTrue(image.waitForExistence(timeout: 5))
        XCTAssertTrue(image.isHittable)
        image.tap()
        XCTAssertTrue(element("reply.viewer.close").waitForExistence(timeout: 5))
        element("reply.viewer.close").tap()
        let reads = element("gate.reads")
        let before = Int(reads.label) ?? 0
        XCTAssertGreaterThan(before, 0)
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 5) || app.state == .runningBackgroundSuspended)
        app.activate()
        XCTAssertFalse(post.waitForNonExistence(timeout: 3.5), "Transient refresh failure erased the bot post")
        XCTAssertGreaterThan(Int(reads.label) ?? 0, before, "Room did not refresh on resume")
        XCTAssertTrue(image.isHittable)
        let link = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "%Orchid")).firstMatch
        XCTAssertTrue(link.waitForExistence(timeout: 5))
        link.tap()
        XCTAssertTrue(element("gate.link").waitForExistence(timeout: 5))
        XCTAssertEqual(element("gate.link").label, "backplane://project/p1")
    }
}
#endif
