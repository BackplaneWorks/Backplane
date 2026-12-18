import XCTest

// Run on a fresh simulator with bun test/phone/streamer-hub.ts 4889 on the Mac.
// xcodebuild -scheme StreamerUI -destination "platform=iOS Simulator,id=$UDID" test
#if targetEnvironment(simulator)
final class StreamerUITests: XCTestCase {
    private let fixture = "http://127.0.0.1:4889"

    private func hub(_ action: String = "") async throws -> Bool {
        var request = URLRequest(url: URL(string: fixture + "/" + action)!)
        request.httpMethod = action.isEmpty ? "GET" : "POST"
        request.cachePolicy = .reloadIgnoringLocalCacheData
        let (data, _) = try await URLSession.shared.data(for: request)
        return try XCTUnwrap(JSONDecoder().decode([String: Bool].self, from: data)["streamer"])
    }

    @MainActor
    private func capture(_ name: String) {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    @MainActor
    func testStreamer() async throws {
        continueAfterFailure = false
        _ = try await hub("off")
        let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
        app.launchEnvironment["BACKPLANE_LINK"] = fixture
        let badge = app.buttons["streamer.off"].firstMatch
        let device = XCUIDevice.shared
        device.orientation = .portrait
        defer { device.orientation = .portrait }

        app.launchEnvironment["BACKPLANE_SELECT"] = "@settings.general"
        app.launch()
        let toggle = app.switches["settings.streamer"].firstMatch
        XCTAssertTrue(toggle.waitForExistence(timeout: 15))
        toggle.tap()
        XCTAssertTrue(badge.waitForExistence(timeout: 5))
        try await Task.sleep(for: .seconds(1))
        let enabled = try await hub()
        XCTAssertTrue(enabled)
        capture("general-on")
        badge.tap()
        XCTAssertTrue(badge.waitForNonExistence(timeout: 5))
        try await Task.sleep(for: .seconds(1))
        let disabled = try await hub()
        XCTAssertFalse(disabled)

        app.launchEnvironment["BACKPLANE_SELECT"] = ""
        app.launch()
        XCTAssertTrue(app.buttons["data.settings"].waitForExistence(timeout: 10))
        try await Task.sleep(for: .seconds(2))
        XCTAssertFalse(badge.exists)
        capture("compact-home-off")
        _ = try await hub("on")
        XCTAssertTrue(badge.waitForExistence(timeout: 10))
        try await Task.sleep(for: .seconds(2))
        capture("compact-home")
        for id in ["data.home.search", "data.home.chat.new", "data.settings", "data.hub"] {
            XCTAssertTrue(app.descendants(matching: .any)[id].firstMatch.isHittable, id)
        }
        app.launchEnvironment["BACKPLANE_SELECT"] = "t1"
        app.launch()
        XCTAssertTrue(badge.waitForExistence(timeout: 10))
        try await Task.sleep(for: .seconds(2))
        capture("compact-thread")
        device.orientation = .landscapeRight
        try await Task.sleep(for: .seconds(2))
        capture("landscape")
        XCTAssertGreaterThan(app.frame.width, app.frame.height)
        device.orientation = .portrait
        app.launchEnvironment["BACKPLANE_SELECT"] = "@settings.machines"
        app.launch()
        XCTAssertTrue(badge.waitForExistence(timeout: 10))
        try await Task.sleep(for: .seconds(2))
        capture("pairing")
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 1))
        let middle = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.4))
        bottom.press(forDuration: 0.05, thenDragTo: middle, withVelocity: .slow, thenHoldForDuration: 1)
        try await Task.sleep(for: .seconds(1))
        capture("switcher")
    }
}
#endif
