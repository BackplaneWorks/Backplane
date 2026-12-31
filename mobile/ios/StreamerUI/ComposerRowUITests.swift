import XCTest

#if targetEnvironment(simulator)
/// The composer's rows and what they gave up: run as ThreadWidthUITests, on a full-screen 13-inch iPad simulator with the Debug app installed.
final class ComposerRowUITests: XCTestCase {
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
    private func el(_ id: String) -> XCUIElement { app.descendants(matching: .any)[id].firstMatch }
    @MainActor private func open(_ width: Int, _ height: Int) throws {
        app.launchEnvironment = ["BACKPLANE_DUO_FRAME": "\(width)x\(height)", "BACKPLANE_WIDE_THREAD": "1"]
        app.launch()
        guard app.frame.width >= 930, app.frame.height >= 930 else { throw XCTSkip("Requires a 13-inch tablet simulator") }
        XCTAssertTrue(el("thread.composer").waitForExistence(timeout: 10))
    }
    private var oneRow: Bool { abs(el("thread.composer").frame.midY - el("data.attach").frame.midY) < 6 }

    /// A short screen has one row, a tall phone two until its field is typed in; every button keeps a 44 pt press area in both.
    @MainActor func testRows() throws {
        for (width, height, row) in [(466, 678, true), (890, 626, true), (626, 890, true), (300, 626, true), (390, 852, false)] {
            try open(width, height)
            XCTAssertEqual(oneRow, row, "\(width)x\(height)")
            XCTAssertFalse(el("data.thread.memory").exists, "no row for the memory")
            for id in ["data.attach", "data.mic", "thread.send"] {
                XCTAssertTrue(el(id).isHittable, id)
                XCTAssertGreaterThanOrEqual(el(id).frame.height, 43.5, id)
                XCTAssertGreaterThanOrEqual(el(id).frame.width, 43.5, id)
            }
        }
        el("thread.composer").tap()
        guard app.keyboards.firstMatch.waitForExistence(timeout: 5) else { throw XCTSkip("Requires the software keyboard") }
        let up = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in self.oneRow }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [up], timeout: 5), .completed, "one row while typing")
        app.typeText("Swap it")
        XCTAssertEqual(el("thread.composer").value as? String, "Swap it", "the field and its keyboard outlive the change of shape")
        XCTAssertTrue(el("thread.send").isHittable && el("thread.send").isEnabled)
        XCTAssertFalse(el("data.mic").exists, "Send has the mic's place on a narrow row")
        app.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 7)) // (a draft is kept: the next launch would open with it)
        XCTAssertTrue(el("data.mic").waitForExistence(timeout: 5), "and gives it back")
    }

    /// What has no row is two presses away: + and Usage & Models, with the memory in the hub's words.
    @MainActor func testMemoryAndUsageInMenu() throws {
        try open(466, 678)
        el("data.attach").tap()
        let usage = app.buttons["data.thread.ctx"].firstMatch
        XCTAssertTrue(usage.waitForExistence(timeout: 5))
        usage.tap()
        XCTAssertTrue(el("data.usage.close").waitForExistence(timeout: 5))
        XCTAssertTrue(el("data.thread.memory").waitForExistence(timeout: 5))
    }
}
#endif
