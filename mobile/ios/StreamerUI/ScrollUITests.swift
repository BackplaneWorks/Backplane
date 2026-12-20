import XCTest

#if targetEnvironment(simulator)
// Run on a fresh simulator with bun test/phone/scroll-hub.ts 4891.
// Keep separate from the default StreamerUI run (which uses port 4889).
final class ScrollUITests: XCTestCase {
    private let fixture = "http://127.0.0.1:4891"

    private func action(_ path: String) async throws -> [String: Int] {
        var req = URLRequest(url: URL(string: fixture + "/" + path)!)
        req.httpMethod = "POST"
        let (data, _) = try await URLSession.shared.data(for: req)
        return try JSONDecoder().decode([String: Int].self, from: data)
    }

    @MainActor private func shot(_ name: String) {
        let frame = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        frame.name = name
        frame.lifetime = .keepAlways
        add(frame)
    }

    @MainActor func testHistory() async throws {
        guard (try? await action("status")) != nil else { throw XCTSkip("Requires the scroll fixture") }
        let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
        app.launchEnvironment["BACKPLANE_LINK"] = fixture
        app.launchEnvironment["BACKPLANE_SELECT"] = "t1"
        app.launch()
        try await Task.sleep(for: .seconds(3))
        shot("initial")
        _ = try await action("stream")
        try await Task.sleep(for: .seconds(2))
        shot("pinned")
        try await Task.sleep(for: .seconds(2))
        shot("before-image")
        _ = try await action("image")
        try await Task.sleep(for: .seconds(1))
        shot("after-image")
        let top = app.coordinate(withNormalizedOffset: CGVector(dx: 0.64, dy: 0.31))
        let bottom = app.coordinate(withNormalizedOffset: CGVector(dx: 0.64, dy: 0.76))
        for _ in 0..<12 {
            if (try await action("status"))["pages"] == 1 { break }
            top.press(forDuration: 0.05, thenDragTo: bottom, withVelocity: .slow, thenHoldForDuration: 0.25)
        }
        try await Task.sleep(for: .milliseconds(450))
        shot("before")
        let page = try await action("release")
        XCTAssertEqual(page["delivered"], 1)
        try await Task.sleep(for: .seconds(1))
        shot("after")
        _ = try await action("stream")
        try await Task.sleep(for: .seconds(4))
        shot("detached")
        let start = try await action("auto")
        let initialPages = try XCTUnwrap(start["delivered"])
        for _ in 0..<20 {
            app.swipeDown(velocity: XCUIGestureVelocity(rawValue: 2900))
            let state = try await action("status")
            if (state["delivered"] ?? 0) > initialPages { break }
        }
        try await Task.sleep(for: .seconds(2))
        let end = try await action("status")
        XCTAssertGreaterThan(end["delivered"] ?? 0, start["delivered"] ?? 0)
        XCTAssertEqual(end["deltas"], 40)
        shot("mid")
    }
}
#endif
