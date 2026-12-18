import XCTest
import UIKit

/// Set TEST_RUNNER_EDITOR_IMAGES to a directory containing 0.png, 1.png and
/// 2.png. The fixture thread contains a folded Read of src/capture.rs:2:9.
final class EditorShots: XCTestCase {
    func testPasteAndOpen() throws {
        let d = Driver("editor")
        guard let dir = d.env["EDITOR_IMAGES"] else { throw XCTSkip("Requires screenshot fixtures") }
        let images = try (0..<3).map { try XCTUnwrap(UIImage(contentsOfFile: "\(dir)/\($0).png")) }
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "t1"]
        d.app.launchArguments = ["-app.alerts", "<false/>"]
        d.app.launch()
        d.skipTour()
        defer { d.shot("last"); d.finish() }
        let field = d.el("thread.composer")
        guard field.waitForExistence(timeout: 25) else { return XCTFail("Thread did not load") }
        field.tap()
        UIPasteboard.general.images = images
        field.press(forDuration: 1)
        let paste = d.label("Paste")
        if !paste.waitForExistence(timeout: 3) { field.tap() }
        d.tap(paste)
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow Paste"]
        if allow.waitForExistence(timeout: 2) { allow.tap() }
        let tray = d.el("data.pending.images")
        guard tray.waitForExistence(timeout: 12) else { return XCTFail("No pasted chips") }
        sleep(1)
        d.shot("composer")
        tray.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 54, dy: 52)).tap()
        let close = d.el("image.full.close")
        XCTAssertTrue(close.waitForExistence(timeout: 3))
        d.shot("wide")
        d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).doubleTap()
        d.shot("zoom")
        d.tap(d.el("data.pending.next"))
        d.shot("tall")
        d.tap(close)
        let keyboardTip = d.app.buttons["Continue"].firstMatch
        if keyboardTip.waitForExistence(timeout: 2) { keyboardTip.tap() }
        let fold = d.label("1 tool call")
        if fold.exists { fold.tap() }
        d.shot("tool")
        let open = d.app.buttons["Open in Editor"].firstMatch
        d.tap(open)
        let desktop = d.label("Open on Paired Desktop")
        XCTAssertTrue(desktop.waitForExistence(timeout: 4))
        d.shot("menu")
        d.tap(desktop)
        sleep(1)
        d.shot("success")
    }
}
