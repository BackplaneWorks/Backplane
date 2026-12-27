import XCTest

#if targetEnvironment(simulator)
// Run bun test/phone/streamer-hub.ts 49273 from the source root.
final class RecoveryUITests: XCTestCase {
    @MainActor func testPlotRecovery() async throws {
        let fixture = "http://127.0.0.1:49273"
        func counts() async throws -> [String: Int] {
            let (data, _) = try await URLSession.shared.data(from: URL(string: fixture + "/recovery")!)
            return try JSONDecoder().decode([String: Int].self, from: data)
        }
        guard (try? await counts()) != nil else { throw XCTSkip("Requires the plot recovery fixture") }
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
        app.launchEnvironment["BACKPLANE_LINK"] = fixture
        app.launchEnvironment["BACKPLANE_SELECT"] = "viewer:t1"
        app.launchEnvironment["BACKPLANE_VTAB"] = "Board"
        app.launchArguments += ["-AppleLanguages", "(en)"]
        app.launch()
        let retry = app.buttons["data.viewer.retry"].firstMatch
        XCTAssertTrue(retry.waitForExistence(timeout: 20), app.debugDescription)
        XCTAssertTrue(retry.isHittable)
        let automatic = try await counts()
        XCTAssertEqual(automatic["board"], 1)
        retry.tap()
        XCTAssertTrue(retry.waitForNonExistence(timeout: 8))
        let schematic = app.buttons["Schematic"].firstMatch
        XCTAssertTrue(schematic.waitForExistence(timeout: 5), app.debugDescription)
        schematic.tap()
        let surface = app.descendants(matching: .any)["data.viewer.surface"].firstMatch
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value BEGINSWITH %@", "1|"), object: surface)
        await fulfillment(of: [expectation], timeout: 10)
        XCTAssertTrue(retry.waitForNonExistence(timeout: 8))
        let final = try await counts()
        XCTAssertEqual(final, ["board": 2, "schematic": 1])
    }
}
#endif
