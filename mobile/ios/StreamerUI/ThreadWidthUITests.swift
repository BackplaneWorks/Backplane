import XCTest

#if targetEnvironment(simulator)
final class ThreadWidthUITests: XCTestCase {
    /// Run on a full-screen 13-inch iPad simulator with the Debug app installed.
    @MainActor func testLongThreadLinkKeepsComposerInsideColumn() throws {
        let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
        for (width, height) in [(466, 678), (626, 890), (890, 626), (382, 678), (300, 626)] {
            app.launchEnvironment = ["BACKPLANE_DUO_FRAME": "\(width)x\(height)", "BACKPLANE_WIDE_THREAD": "1"]
            app.launch()
            defer { app.terminate() }
            guard app.frame.width >= 930, app.frame.height >= 930 else { throw XCTSkip("Requires a 13-inch tablet simulator") }
            // duoDebugFrame places the test column 40 points from the leading edge.
            let left = app.frame.minX + 40
            let right = left + CGFloat(width)
            for id in ["data.entry.launched", "data.thread.memory", "thread.composer", "data.mic", "data.attach", "thread.send"] {
                let item = app.descendants(matching: .any)[id].firstMatch
                XCTAssertTrue(item.waitForExistence(timeout: 5), id)
                XCTAssertGreaterThan(item.frame.width, 0, id)
                XCTAssertGreaterThanOrEqual(item.frame.minX, left - 1, "\(id) at \(width)")
                XCTAssertLessThanOrEqual(item.frame.maxX, right + 1, "\(id) at \(width)")
            }
        }
    }
}
#endif
