// A real press on "Move <bot> to this computer" (Settings > Machines & devices, `settings.home.move`) in the app on the simulator, with a
// picture before and after: the Mac side of ios-shots.sh's `movehere-<lang>` (ios-mac.sh movehere). Nothing is asserted about the hub here;
// the driver asks hub A where the bot lives afterwards.
// env (given as TEST_RUNNER_<name> to xcodebuild): BP_LINK (hub A's link with its token), BP_LANG (en), BP_OUT (a folder for the pictures),
// BP_APP (the app's bundle id).
// A second test, `testDismiss` (ios-mac.sh dismiss, the driver's `dismiss-<lang>` on the held state `failed`): the main list draws the line of
// a move that did not happen with its × (`data.home.away.dismiss`); the × is pressed and the list is pictured with the row gone
// (ios-failed-<lang>-dismissed.png). The driver asks hub A for its presence before and after.
// The stale line (`settings.home.stale`) is not pressed for here: the first press's answer takes the button away before a second touch lands.
// `testPrompt` (ios-mac.sh prompt, the driver's `allow-<lang>` and `skip-<lang>` on the held state `prompt`): the main list draws the
// second-machine prompt as a Needs-you item; BP_ACT (allow | skip) names the button pressed (`data.prompt.second.allow`, `.skip`), pictured
// before and after with the item gone (ios-prompt-<lang>-<act>-{1-before,2-after}.png, -ui.txt). The driver asks hub A for its prompt and
// its decision before and after.
// `testMachines` (ios-mac.sh machines, the driver's `machines-<state>-<lang>`): Settings > Machines & devices of a held state BP_STATE, its
// top pictured, then scrolled to the one button that moves the bot's home back (when there is one) and to the Cloud VM's price card
// (`machines.cost`, when the hub sends one): ios-machines-<state>-<lang>-{1-top,2-move,3-cost}.png, -ui.txt (how many move buttons of each
// kind the screen holds, and the card's words). Nothing is pressed.
// `testTools` (ios-mac.sh tools, the driver's `tools-<lang>` on the held state `prompt` once the driver answered the prompt Allow): Settings >
// Machines & devices has, under the paired machine's row, whether the bot may run builds and tools there with the one button that changes it
// (`machines.page.machine-tools-stop` | `-allow`). It is scrolled to, pictured, and pressed both ways: ios-tools-<lang>-{1-allowed,2-stopped,
// 3-allowed-again}.png, -ui.txt (the row's words, where they start from the left beside the machine's own row, and whether they are on screen).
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
        let buttons = (app.buttons.matching(identifier: "settings.home.move").allElementsBoundByIndex + app.buttons.matching(identifier: "machines.page.machine-home").allElementsBoundByIndex).map(\.label)
        let cross = app.buttons.matching(identifier: "data.home.away.dismiss").allElementsBoundByIndex.map(\.label)
        let fleet = app.descendants(matching: .any).matching(identifier: "data.fleet.bar").allElementsBoundByIndex.map(\.label)
        said += "\(step)\n  texts: \(texts.joined(separator: " | "))\n  move button: \(buttons.isEmpty ? "(none)" : buttons.joined(separator: " | "))\n  dismiss ×: \(cross.isEmpty ? "(none)" : cross.joined(separator: " | "))\n  fleet bar: \(fleet.isEmpty ? "(none)" : fleet.joined(separator: " | "))\n"
        try? said.write(toFile: ui.hasPrefix("/") ? ui : stem + ui, atomically: true, encoding: .utf8)
    }

    /// Scroll the page until the element can be touched (short drags, so nothing is thrown past).
    private func reach(_ el: XCUIElement, _ app: XCUIApplication) {
        for _ in 0..<30 where !el.isHittable {
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)).press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.4)))
            usleep(300_000)
        }
    }
    private func labels(_ app: XCUIApplication, _ id: String) -> String {
        let all = app.descendants(matching: .any).matching(identifier: id).allElementsBoundByIndex.map(\.label)
        return all.isEmpty ? "(none)" : all.joined(separator: " | ")
    }

    func testDelivery() throws {
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_SELECT": try XCTUnwrap(env["BP_ACT"])]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        let status = app.staticTexts["queue.delivery"]
        let edit = app.buttons.matching(identifier: "queue.o-edit")
        let remove = app.buttons.matching(identifier: "queue.o-remove")
        let base = out + "/ios-delivery-\(lang)-"
        let composer = app.textViews["thread.composer"]
        let send = app.buttons["thread.send"]
        func sendMessage(_ message: String) {
            XCTAssertTrue(composer.waitForExistence(timeout: 40))
            composer.tap()
            composer.typeText(message)
            send.tap()
        }
        func waitForStatus(_ part: String) -> Bool {
            let match = NSPredicate(format: "exists == true AND label CONTAINS %@", part)
            return XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: match, object: status)], timeout: 50) == .completed
        }
        func waitForRemoval() -> Bool {
            let gone = NSPredicate(format: "exists == false")
            return XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: gone, object: status)], timeout: 60) == .completed
        }
        let marker = env["BP_STATE"] == "big" ? "big" : "waiting"
        if marker == "big" {
            XCTAssertTrue(waitForStatus("256"))
            shot(base + "too-large")
            return
        }
        let first = "120"
        let second = "240"
        sendMessage(first)
        XCTAssertTrue(waitForStatus("hub-b"))
        XCTAssertTrue(status.label.contains("Bub"))
        XCTAssertEqual(edit.count, 1)
        XCTAssertEqual(remove.count, 1)
        shot(base + "waiting")
        sleep(2)
        remove.firstMatch.tap()
        XCTAssertTrue(waitForRemoval())
        XCTAssertFalse(app.staticTexts["120"].exists)
        shot(base + "removed")
        sendMessage(second)
        XCTAssertTrue(waitForStatus("hub-b"))
        shot(base + "before-wake")
        XCTAssertTrue(waitForRemoval())
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", second)).firstMatch.waitForExistence(timeout: 30))
        // Reopen from the recipient's mirrored history after verifying the live queue cleared.
        app.terminate()
        app.launch()
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", second)).firstMatch.waitForExistence(timeout: 30))
        XCTAssertFalse(status.exists)
        shot(base + "delivered")
    }

    func testPolicy() throws {
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_SELECT": try XCTUnwrap(env["BP_ACT"])]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        let base = out + "/ios-policy-\(lang)-"
        let expectedTask = lang == "ja" ? "Lab Mac で acme/psu を使って実行されます。" : "Will run on Lab Mac using acme/psu."
        XCTAssertTrue(app.staticTexts[expectedTask].waitForExistence(timeout: 40))
        let longer = app.buttons[lang == "ja" ? "長めに許可" : "Allow longer"]
        XCTAssertTrue(longer.waitForExistence(timeout: 20))
        let lead = lang == "ja" ? "選んだ日時まで、このスレッドでの Bash 呼び出しをすべて許可します。" : "Allow all Bash calls in this thread until the selected time."
        let session = lang == "ja" ? "このセッション中の Bash 呼び出しをすべて許可" : "Allow all Bash calls for this session"
        XCTAssertTrue(app.staticTexts[lead].exists)
        XCTAssertTrue(app.buttons[session].exists)
        shot(base + "before")
        longer.tap()
        let predicate = lang == "ja"
            ? NSPredicate(format: "label ENDSWITH %@ AND label CONTAINS %@", "まで許可", "月")
            : NSPredicate(format: "label BEGINSWITH %@", "Allow until ")
        let preset = app.buttons.matching(predicate).firstMatch
        XCTAssertTrue(preset.waitForExistence(timeout: 8))
        shot(base + "scope")
        preset.tap()
        let back = app.buttons["data.back"]
        XCTAssertTrue(back.waitForExistence(timeout: 15))
        back.tap()
        let settings = app.buttons["data.settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 12))
        settings.tap()
        let permissions = app.buttons["settings.permissions"]
        XCTAssertTrue(permissions.waitForExistence(timeout: 12))
        permissions.tap()
        let active = app.staticTexts[lang == "ja" ? "有効" : "Active"]
        XCTAssertTrue(active.waitForExistence(timeout: 20))
        XCTAssertTrue(app.staticTexts[lang == "ja" ? "Bub でのすべての呼び出し" : "All calls in Bub"].exists)
        shot(base + "granted")
        app.buttons[lang == "ja" ? "取り消す" : "Revoke"].tap()
        let confirm = app.buttons[lang == "ja" ? "取り消しを確定" : "Confirm revoke"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 6))
        XCTAssertTrue(active.exists)
        shot(base + "confirm")
        confirm.tap()
        XCTAssertTrue(app.staticTexts[lang == "ja" ? "取消済み" : "Revoked"].waitForExistence(timeout: 12))
        XCTAssertFalse(active.exists)
        shot(base + "revoked")
    }

    func testMemoryConflict() throws {
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_TAB": "focus"]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        let base = out + "/ios-memory-\(lang)-"
        let card = app.descendants(matching: .any)["data.memory.conflict"]
        let local = app.buttons["data.memory.conflict.keep.0"]
        let remote = app.buttons["data.memory.conflict.keep.1"]
        XCTAssertTrue(local.waitForExistence(timeout: 40), "no memory conflict in Needs you")
        XCTAssertTrue(remote.exists)
        XCTAssertTrue(local.label.contains("hub-a"))
        XCTAssertTrue(remote.label.contains("hub-b"))
        let head = app.descendants(matching: .any)["data.section.needs"]
        XCTAssertTrue(head.label.contains(lang == "ja" ? "要対応" : "NEEDS YOU"))
        shot(base + "before")
        let keep = lang == "ja" ? remote : local
        XCTAssertTrue(keep.isHittable)
        keep.tap()
        let gone = NSPredicate(format: "exists == false")
        XCTAssertEqual(XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: gone, object: card)], timeout: 30), .completed)
        XCTAssertFalse(head.exists)
        shot(base + "after")
    }

    func testPrompt() throws {
        continueAfterFailure = true
        let act = env["BP_ACT"] ?? "allow"
        let base = out + "/ios-prompt-\(lang)-\(act)"
        ui = base + "-ui.txt"
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_TAB": "focus"]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        let button = app.buttons[act == "skip" ? "data.prompt.second.skip" : "data.prompt.second.allow"]
        XCTAssertTrue(button.waitForExistence(timeout: 40), "the prompt is not drawn")
        sleep(3)
        func tell(_ step: String) {
            said += "\(step)\n  texts: \(app.staticTexts.allElementsBoundByIndex.map(\.label).filter { !$0.isEmpty }.joined(separator: " | "))\n"
            said += "  prompt: \(labels(app, "data.prompt.second.text"))\n  allow: \(labels(app, "data.prompt.second.allow"))\n  skip: \(labels(app, "data.prompt.second.skip"))\n  hint: \(labels(app, "data.prompt.second.hint"))\n"
            said += "  needs-you head: \(labels(app, "data.section.needs"))\n  focus pane head: \(labels(app, "data.pane.head.focus"))\n  all clear: \(labels(app, "data.inbox.clear"))\n  error: \(labels(app, "data.prompt.second.error"))\n"
            try? said.write(toFile: ui, atomically: true, encoding: .utf8)
        }
        tell("before"); shot(base + "-1-before")
        XCTAssertTrue(button.isHittable, "the button cannot be touched")
        button.tap()
        let gone = NSPredicate(format: "exists == false")
        let done = XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: gone, object: button)], timeout: 30) == .completed
        sleep(2)
        tell(done ? "after \(act) (the prompt is gone)" : "after 30 s (the prompt is still drawn)"); shot(base + "-2-after")
        XCTAssertTrue(done, "the prompt was still drawn 30 s after the press")
        XCTAssertFalse(app.descendants(matching: .any)["data.prompt.second"].exists, "the item is still drawn")
    }

    func testMachines() throws {
        continueAfterFailure = true
        let base = out + "/ios-machines-\(env["BP_STATE"] ?? "state")-\(lang)"
        ui = base + "-ui.txt"
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_SELECT": "@settings.machines"]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        // the hub's rows are there once the page's own heading is
        XCTAssertTrue(app.buttons["machines.page.machine-code"].waitForExistence(timeout: 40), "the Machines rows are not drawn")
        sleep(3)
        let own = app.buttons.matching(identifier: "settings.home.move"), row = app.buttons.matching(identifier: "machines.page.machine-home")
        func tell(_ step: String) {
            said += "\(step)\n  move buttons: settings.home.move \(own.count) [\(labels(app, "settings.home.move"))], machines.page.machine-home \(row.count) [\(labels(app, "machines.page.machine-home"))]\n"
            said += "  cost card: \(labels(app, "machines.cost"))\n  texts: \(app.staticTexts.allElementsBoundByIndex.map(\.label).filter { !$0.isEmpty }.joined(separator: " | "))\n"
            try? said.write(toFile: ui, atomically: true, encoding: .utf8)
        }
        tell("top"); shot(base + "-1-top")
        XCTAssertLessThanOrEqual(own.count + row.count, 1, "the move is offered more than once")
        if row.count > 0 { reach(row.firstMatch, app); usleep(600_000); shot(base + "-2-move") }
        let cost = app.descendants(matching: .any)["machines.cost"]
        if cost.exists {
            // the card with the row it belongs to, its label above it
            for _ in 0..<40 where cost.frame.maxY > app.frame.height * 0.75 || !cost.isHittable {
                app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)).press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)))
                usleep(300_000)
            }
            usleep(600_000); tell("at the cost card"); shot(base + "-3-cost")
        } else { tell("no cost card on the page") }
    }

    func testTools() throws {
        continueAfterFailure = true
        let base = out + "/ios-tools-\(lang)"
        ui = base + "-ui.txt"
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_SELECT": "@settings.machines"]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        let stop = app.buttons["machines.page.machine-tools-stop"], allow = app.buttons["machines.page.machine-tools-allow"]
        XCTAssertTrue(stop.waitForExistence(timeout: 40), "the row is not drawn, or does not offer Stop allowing")
        sleep(3)
        // the row whole on the screen with the machine's own row above it: its button no lower than three quarters down
        func place(_ b: XCUIElement) {
            for _ in 0..<40 where b.frame.maxY > app.frame.height * 0.75 || !b.isHittable {
                app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)).press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.55)))
                usleep(300_000)
            }
            usleep(600_000)
        }
        // every text and button on the screen between the machine's row and the row's button, with where it starts from the left and its top
        func tell(_ step: String, _ b: XCUIElement) {
            let screen = app.frame
            func at(_ e: XCUIElement) -> String { let f = e.frame; return "x \(Int(f.minX)) y \(Int(f.minY))…\(Int(f.maxY))\(screen.contains(f) ? "" : " (not whole on screen)")" }
            let texts = app.staticTexts.allElementsBoundByIndex.filter { !$0.label.isEmpty && $0.frame.maxY > 0 && $0.frame.minY < screen.height }
            said += "\(step)\n  button: \(b.exists ? "\"\(b.label)\" \(at(b)) hittable \(b.isHittable)" : "(none)")\n"
            said += "  stop buttons \(app.buttons.matching(identifier: "machines.page.machine-tools-stop").count), allow buttons \(app.buttons.matching(identifier: "machines.page.machine-tools-allow").count)\n"
            for t in texts where t.frame.maxY <= b.frame.maxY + 4 && t.frame.minY >= b.frame.minY - 260 { said += "  text \(at(t)): \(t.label)\n" }
            said += "  on screen: \(texts.map(\.label).joined(separator: " | "))\n"
            try? said.write(toFile: ui, atomically: true, encoding: .utf8)
        }
        // the page as it opened, before the row is scrolled to: the set-up list for the paired machine, its lead sentence over the steps
        said += "0 set-up (the page as it opened)\n  on screen: \(app.staticTexts.allElementsBoundByIndex.filter { !$0.label.isEmpty && $0.frame.maxY > 0 && $0.frame.minY < app.frame.height }.map(\.label).joined(separator: " | "))\n"
        try? said.write(toFile: ui, atomically: true, encoding: .utf8)
        shot(base + "-0-setup")
        place(stop); tell("1 allowed (as the page opened)", stop); shot(base + "-1-allowed")
        XCTAssertTrue(stop.isHittable, "Stop allowing cannot be touched")
        stop.tap()
        XCTAssertTrue(allow.waitForExistence(timeout: 30), "30 s after Stop allowing the row does not offer Allow")
        sleep(4)   // the driver's watch on hub A looks twice a second: the state is held long enough to be seen there
        XCTAssertFalse(stop.exists, "Stop allowing is still offered")
        place(allow); tell("2 stopped (after a press on Stop allowing)", allow); shot(base + "-2-stopped")
        XCTAssertTrue(allow.isHittable, "Allow cannot be touched")
        allow.tap()
        XCTAssertTrue(stop.waitForExistence(timeout: 30), "30 s after Allow the row does not offer Stop allowing")
        sleep(4)
        XCTAssertFalse(allow.exists, "Allow is still offered")
        place(stop); tell("3 allowed again (after a press on Allow)", stop); shot(base + "-3-allowed-again")
    }

    func testMoveHere() throws {
        continueAfterFailure = true
        let app = XCUIApplication(bundleIdentifier: env["BP_APP"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_LINK": try XCTUnwrap(env["BP_LINK"]), "BACKPLANE_SELECT": "@settings.machines"]
        app.launchArguments = ["-AppleLanguages", "(\(lang))", "-AppleLocale", lang, "-app.lang", lang]
        app.launch()
        // the move is offered once: by the hub's Machines row (`machines.page.machine-home`) when the page has one, else by the presence
        // (`settings.home.move`); whichever the screen holds is pressed
        let own = app.buttons["settings.home.move"], row = app.buttons["machines.page.machine-home"]
        let offered = NSPredicate { _, _ in own.exists || row.exists }
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(predicate: offered, object: nil)], timeout: 40), .completed, "no button moves the bot here")
        sleep(3)
        let move = row.exists ? row : own
        said += "move buttons: settings.home.move \(app.buttons.matching(identifier: "settings.home.move").count), machines.page.machine-home \(app.buttons.matching(identifier: "machines.page.machine-home").count)\n"
        reach(move, app)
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
