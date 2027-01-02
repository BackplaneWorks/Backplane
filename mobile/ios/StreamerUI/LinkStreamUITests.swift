import XCTest
import UIKit

#if targetEnvironment(simulator)
final class LinkStreamUITests: XCTestCase {
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
    private let chat = [
        ("Older reply", "https://example.org"),
        ("Other thread", "backplane://thread/other"),
        ("Live file", "bppath:/src/main.swift"),
        ("person@example.org", "mailto:person@example.org"),
        ("https://tool.example.org", "https://tool.example.org"),
        ("https://note.example.org", "https://note.example.org"),
    ]
    private let work = [("data.work.open-thread.child", "backplane://thread/child")]

    @MainActor private func find(_ name: String) -> XCUIElement {
        let match = NSPredicate(format: "label == %@ OR identifier == %@", name, name)
        let item = app.descendants(matching: .any).matching(match).firstMatch
        XCTAssertTrue(item.waitForExistence(timeout: 8), name)
        return item
    }

    @MainActor private func launch(tray: Bool, environment: [String: String] = ["BP_LINK_CANDIDATE": "1"]) {
        continueAfterFailure = false
        app.terminate()
        app.launchEnvironment = environment
        app.launchEnvironment["BP_GATE_SCENE"] = tray ? "work-links" : "links"
        app.launchArguments = ["-AppleLanguages", "(en)", "-BackplaneLang", "en"]
        app.launch()
        _ = find("gate.stream")
        if !tray {
            // Read at the top, away from the growing end of the reply.
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25))
            start.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7)),
                        withVelocity: XCUIGestureVelocity(3200), thenHoldForDuration: 0)
            let fold = find("data.fold.fetch")
            fold.tap()
            _ = find("https://tool.example.org")
        }
    }

    @MainActor private func check(tray: Bool) {
        launch(tray: tray)
        let stream = find("gate.stream")
        let first = stream.label
        let receipt = find("gate.opens")
        // Screen coordinates send touch-down and touch-up to UIKit even
        // while the view is changing. An AX action can bypass the gesture.
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let taps = (tray ? work : chat).map { (name, url) in
            let box = find(name).frame
            XCTAssertTrue(app.frame.contains(box), name)
            return (origin.withOffset(CGVector(dx: min(box.midX, box.minX + 28), dy: box.midY)), url)
        }
        var count = 0
        for _ in 0..<10 {
            for (point, url) in taps {
                point.press(forDuration: 0.13)
                count += 1
                XCTAssertEqual(receipt.label, "\(count) \(url)")
            }
        }
        XCTAssertNotEqual(stream.label, first)
        XCTAssertEqual(receipt.label, "\(count) \(taps.last!.1)")
        if !tray {
            find("data.entry.skilltext").tap()
            _ = find("data.skill.card")
        }
    }

    @MainActor func testSelectionWhileWriting() {
        launch(tray: false)
        find("Select these words.").press(forDuration: 1)
        find("data.entry.select").tap()
        _ = find("data.select.text")
        XCTAssertTrue(find("gate.opens").label.hasPrefix("0"))
    }

    // Run separately against the disposable hub. The runner sets BP_LINK_PROBE
    // in its own xctestrun. The app only receives the temporary pairing.
    @MainActor func testProbe() throws {
        let env = ProcessInfo.processInfo.environment
        guard let mode = env["BP_LINK_PROBE"] else { throw XCTSkip("Set BP_LINK_PROBE for a disposable hub") }
        let busy = mode.contains("stream")
        let tray = mode.contains("work")
        var launchValues = ["BP_LINK_CANDIDATE": mode.contains("candidate") ? "1" : "0"]
        if busy {
            let control = URL(string: "http://127.0.0.1:3977/token")!
            let token = try String(contentsOf: control, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
            launchValues["BP_LINK_HUB"] = "1"
            launchValues["BACKPLANE_LINK"] = "http://127.0.0.1:3976/#token=" + token
        } else {
            launchValues["BP_LINK_IDLE"] = "1"
        }
        launch(tray: tray, environment: launchValues)
        let stream = find("gate.stream")
        let first = stream.label
        let receipt = find("gate.opens"), finger = find("gate.finger")
        let origin = app.coordinate(withNormalizedOffset: .zero)
        let points = (tray ? work : chat).map { (name, url) in
            let box = find(name).frame
            print("LINKBOX", mode, name, box)
            XCTAssertTrue(app.frame.contains(box), name)
            return (origin.withOffset(CGVector(dx: min(box.midX, box.minX + 28), dy: box.midY)), url)
        }
        var sent = 0
        for _ in 0..<(busy ? 10 : 3) {
            for (point, url) in points {
                sent += 1
                point.press(forDuration: 0.13)
                print("LINKTAP", mode, sent, url, finger.label, receipt.label)
            }
        }
        Thread.sleep(forTimeInterval: 0.5)
        print("LINKEND", mode, sent, first, stream.label, receipt.label)
        if busy { XCTAssertNotEqual(stream.label, first) }
        if !tray {
            for dy in [-13, -8, 8, 13] {
                points[0].0.withOffset(CGVector(dx: 0, dy: CGFloat(dy))).press(forDuration: 0.13)
                print("LINKEDGE", mode, dy, finger.label, receipt.label)
            }
            find("data.entry.skilltext").tap()
            print("LINKPILL", mode, app.descendants(matching: .any).matching(identifier: "data.skill.card").firstMatch.waitForExistence(timeout: 2))
        }
    }

    @MainActor func testOneOpenPerTap() {
        check(tray: false)
        check(tray: true)
    }
}
#endif
