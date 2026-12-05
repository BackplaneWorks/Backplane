// A real press on "Move <bot> to this computer" (Settings > Machines & devices, `settings.home.move`) in the app on the simulator, with a
// picture before and after: the Mac side of ios-shots.sh's `movehere-<lang>` (ios-mac.sh movehere). Nothing is asserted about the hub here;
// the driver asks hub A where the bot lives afterwards.
// env (given as TEST_RUNNER_<name> to xcodebuild): BP_LINK (hub A's link with its token), BP_LANG (en), BP_OUT (a folder for the pictures),
// BP_APP (the app's bundle id).
// A second test, `testDismiss` (ios-mac.sh dismiss, the driver's `dismiss-<lang>` on the held state `failed`): the main list draws the line of
// a move that did not happen with its × (`data.home.away.dismiss`); the × is pressed and the list is pictured with the row gone
// (ios-failed-<lang>-dismissed.png). The driver asks hub A for its presence before and after.
// The stale line (`settings.home.stale`) is not pressed for here: the first press's answer takes the button away before a second touch lands.
import XCTest

final class MoveHere: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private var lang: String { env["BP_LANG"] ?? "en" }
    private var out: String { env["BP_OUT"] ?? NSTemporaryDirectory() }
    private var stem: String { out + "/ios-movehere-\(lang)-" }
    private var ui = "ui.txt"
    private var said = ""

    private func shot(_ name: String) {
        let png = XCUIScreen.main.screenshot().pngRepresentation
        XCTAssertNoThrow(try png.write(to: URL(fileURLWithPath: (name.hasPrefix("/") ? name : stem + name) + ".png")))
    }
    /// What the screen says, as the app's own labels (the proof beside the picture).
    private func say(_ step: String, _ app: XCUIApplication) {
        let texts = app.staticTexts.allElementsBoundByIndex.map(\.label).filter { !$0.isEmpty }
        let buttons = app.buttons.matching(identifier: "settings.home.move").allElementsBoundByIndex.map(\.label)
        let cross = app.buttons.matching(identifier: "data.home.away.dismiss").allElementsBoundByIndex.map(\.label)
        let fleet = app.descendants(matching: .any).matching(identifier: "data.fleet.bar").allElementsBoundByIndex.map(\.label)
        said += "\(step)\n  texts: \(texts.joined(separator: " | "))\n  move button: \(buttons.isEmpty ? "(none)" : buttons.joined(separator: " | "))\n  dismiss ×: \(cross.isEmpty ? "(none)" : cross.joined(separator: " | "))\n  fleet bar: \(fleet.isEmpty ? "(none)" : fleet.joined(separator: " | "))\n"
        try? said.write(toFile: ui.hasPrefix("/") ? ui : stem + ui, atomically: true, encoding: .utf8)
    }

    func testMoveHere() throws {
        continueAfterFailure = true
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_SELECT": "@settings.machines"]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        let move = app.buttons["settings.home.move"]
        XCTAssertTrue(move.waitForExistence(timeout: 40), "the button is not offered")
        sleep(3)
        say("before", app); shot("1-before")
        move.tap()
        usleep(400_000)
        say("0.4 s after the press", app); shot("2-pressed")
        // done when the button is no longer offered: the bot lives here again
        let gone = NSPredicate(format: "exists == false")
        let done = XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: gone, object: move)], timeout: 90) == .completed
        sleep(2)
        say(done ? "after (the button is gone)" : "after 90 s (the button is still offered)", app); shot("2-after")
        XCTAssertTrue(done, "the button was still offered 90 s after the press")
    }

    func testDismiss() throws {
        continueAfterFailure = true
        ui = out + "/ios-dismiss-\(lang)-ui.txt"
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"])]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        let cross = app.buttons["data.home.away.dismiss"]
        XCTAssertTrue(cross.waitForExistence(timeout: 40), "the × is not offered")
        sleep(3)
        say("before", app); shot(out + "/ios-failed-\(lang)-dismiss-before")
        cross.tap()
        let gone = NSPredicate(format: "exists == false")
        let done = XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: gone, object: cross)], timeout: 30) == .completed
        sleep(2)
        say(done ? "after (the × is gone)" : "after 30 s (the × is still drawn)", app); shot(out + "/ios-failed-\(lang)-dismissed")
        XCTAssertTrue(done, "the × was still drawn 30 s after the press")
        XCTAssertFalse(app.descendants(matching: .any)["data.home.away"].exists, "the line is still drawn")
    }
}
