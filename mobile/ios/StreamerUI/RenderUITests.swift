import XCTest

#if targetEnvironment(simulator)
// Run bun test/phone/streamer-hub.ts 4897 from the source root.
final class RenderUITests: XCTestCase {
    @MainActor func testBoardCapture() async throws {
        let fixture = "http://127.0.0.1:4897"
        guard (try? await URLSession.shared.data(from: URL(string: fixture)!)) != nil else {
            throw XCTSkip("Requires the renderer fixture")
        }
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
        app.launchEnvironment["BACKPLANE_LINK"] = fixture
        app.launchEnvironment["BACKPLANE_SELECT"] = "viewer:t1"
        app.launchEnvironment["BACKPLANE_VTAB"] = "Board"
        app.launchArguments += ["-AppleLanguages", "(en)"]
        app.launch()
        let button = app.buttons["viewer.sexcrandr"].firstMatch
        XCTAssertTrue(button.waitForExistence(timeout: 20))
        XCTAssertTrue(button.wait(for: \.isEnabled, toEqual: true, timeout: 8))
        button.tap()
        let start = app.buttons["sexcrandr.render"].firstMatch
        XCTAssertTrue(start.waitForExistence(timeout: 10))
        start.tap()
        XCTAssertTrue(app.staticTexts["sexcrandr.progress"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["Save"].firstMatch.waitForExistence(timeout: 12))
        XCTAssertTrue(app.buttons["Share"].firstMatch.exists)
        let copy = app.buttons["sexcrandr.copy"].firstMatch
        XCTAssertTrue(copy.isHittable)
        copy.tap()
        XCTAssertTrue(copy.wait(for: \.label, toEqual: "Copied", timeout: 2))
        XCTAssertTrue(copy.wait(for: \.isEnabled, toEqual: true, timeout: 3))
    }
}
#endif
