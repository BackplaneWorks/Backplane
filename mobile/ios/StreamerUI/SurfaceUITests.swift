import XCTest

// The real system surfaces, driven as a person would: the Dynamic Island held open, the Lock Screen, widgets put on the Home Screen, and the app's own pages. Each test writes
// PNGs to $SURFACE_SHOTS (a folder on the Mac; the runner in a simulator may write there). Island and Lock Screen need no hub; the rest take SURFACE_LINK, a pairing link.
//   TEST_RUNNER_SURFACE_SHOTS=/tmp/shots TEST_RUNNER_SURFACE_LINK=http://…/#token=… xcodebuild test -scheme StreamerUI -only-testing:StreamerUI/SurfaceUITests …
#if targetEnvironment(simulator)
final class SurfaceUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private let board = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
    private var link: String { env["SURFACE_LINK"] ?? "" }

    /// XCTest waits a minute for an open system menu to come to rest, which it never does. WebDriverAgent turns the same wait off; each test here sleeps where it must.
    private static let quick: Void = {
        guard let c = NSClassFromString("XCUIApplicationProcess") else { return }
        for name in ["waitForQuiescenceIncludingAnimationsIdle:", "waitForQuiescenceIncludingAnimationsIdle:isPreEvent:"] {
            guard let m = class_getInstanceMethod(c, NSSelectorFromString(name)) else { continue }
            let none: @convention(block) (AnyObject, Bool, Bool) -> Void = { _, _, _ in }
            method_setImplementation(m, imp_implementationWithBlock(none))
        }
    }()
    override func setUp() async throws {
        guard env["SURFACE_SHOTS"] != nil else { throw XCTSkip("Requires SURFACE_SHOTS") }
        if env["SURFACE_REST"] == nil { _ = Self.quick }
        continueAfterFailure = true
    }
    @MainActor private func shot(_ name: String) {
        let png = XCUIScreen.main.screenshot().pngRepresentation
        do { try png.write(to: URL(fileURLWithPath: env["SURFACE_SHOTS"]!).appendingPathComponent(name + ".png")) } catch { XCTFail("\(name): \(error)") }
    }
    @MainActor private func start(_ e: [String: String] = [:], lang: String = "en", args: [String] = []) {
        app.terminate()
        app.launchEnvironment = e
        if !link.isEmpty { app.launchEnvironment["BACKPLANE_LINK"] = link; app.launchEnvironment["BACKPLANE_LINK_KEEP"] = "1" }
        if let a = env["SURFACE_AGE"] { app.launchEnvironment["BACKPLANE_GLANCE_AGE"] = a }
        if let f = env["SURFACE_FOCUS"] { app.launchEnvironment["BACKPLANE_FOCUS"] = f }
        app.launchArguments = ["-BackplaneLang", lang, "-AppleLanguages", "(\(lang))"] + (name.contains("testAlerts") ? [] : ["-alerts.later.at", "9999999999"]) + args
        app.launch()
    }
    @MainActor private func allowAlerts() {
        for t in ["Allow", "Allow While Using App", "OK"] { let b = board.buttons[t].firstMatch; if b.waitForExistence(timeout: 1) { b.tap() } }
    }
    private func lockButton() { XCUIDevice.shared.perform(NSSelectorFromString("pressLockButton")) }

    @MainActor func testIsland() async throws {
        for (n, scenario) in (env["SURFACE_SCENARIOS"] ?? "working,single,needs,risky,done,stale,private,voice").split(separator: ",").map(String.init).enumerated() {
            start(["BP_ISLAND_SCENARIO": scenario], lang: env["SURFACE_LANG"] ?? "en")
            sleep(scenario == "done" ? 3 : 4)
            XCUIDevice.shared.press(.home); sleep(scenario == "stale" ? 6 : 2)
            shot("island-\(scenario)-compact")
            let island = board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.035))
            island.press(forDuration: 1.4); sleep(1)
            shot("island-\(scenario)-expanded")
            if env["SURFACE_STOP"] != nil { // the first press asks, and names the thread
                let stop = board.buttons["Stop"].firstMatch
                if stop.waitForExistence(timeout: 3) { stop.tap(); sleep(2); shot("island-\(scenario)-stop") } else { XCTFail("no Stop in the island") }
            }
            board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.9)).tap(); sleep(1)
            lockButton(); sleep(2); lockButton(); sleep(2)
            if n == 0 { allowAlerts() }
            shot("lock-\(scenario)")
            lockButton(); sleep(1); lockButton(); sleep(1)
            XCUIDevice.shared.press(.home); sleep(1)
        }
    }
    /// The app's own pages against real hubs: the quick bar, what needs the person, the talk screen, settings and the studio.
    @MainActor func testPages() async throws {
        try XCTSkipIf(link.isEmpty, "Requires SURFACE_LINK")
        let theme = env["SURFACE_THEME"] ?? "light", lang = env["SURFACE_LANG"] ?? "en", tag = env["SURFACE_TAG"] ?? theme
        XCUIDevice.shared.appearance = theme == "dark" ? .dark : .light
        for page in (env["SURFACE_PAGES"] ?? "home,thread,needs,surfaces,widgets,settings,talk").split(separator: ",").map(String.init) {
            var e = ["BACKPLANE_THEME": theme]
            switch page {
            case "home": break
            case "thread": e["BACKPLANE_SELECT"] = "w2"
            case "needs": e["BACKPLANE_OPEN_URL"] = "backplane://needs"
            case "talk": e["BACKPLANE_OPEN_URL"] = "backplane://talk"; e["BACKPLANE_TALK_FAKE"] = env["SURFACE_SAY"] ?? "How is the watch board going?"
            default: e["BACKPLANE_SELECT"] = "@" + page
            }
            if let z = env["SURFACE_SIZE"] { e["BACKPLANE_WIDGET_SIZE"] = z }
            start(e, lang: lang, args: (env["SURFACE_TYPE"].map { ["-UIPreferredContentSizeCategoryName", $0] } ?? []))
            _ = app.wait(for: .runningForeground, timeout: 10); sleep(page == "talk" ? 5 : 6)
            shot("app-\(page)-\(tag)")
            if page == "needs", env["SURFACE_STOP"] != nil { let b = app.buttons["surface.needs.stop"].firstMatch; if b.waitForExistence(timeout: 4) { b.tap(); sleep(1); shot("app-needs-stop-\(tag)") } else { XCTFail("no Stop in the list") } }
            if page == "talk" { for _ in 0..<25 where app.staticTexts["surface.talk.phase"].firstMatch.label != "Speaking" { sleep(1) }; sleep(1); shot("app-talk-reply-\(tag)") }
            if page == "surfaces" || page == "widgets" { app.swipeUp(); sleep(1); shot("app-\(page)-2-\(tag)") }
        }
    }
    /// Allow pressed in the app: the request leaves the list only when the hub says so.
    @MainActor func testAnswer() async throws {
        try XCTSkipIf(link.isEmpty, "Requires SURFACE_LINK")
        start()
        let allow = app.buttons["surface.allow"].firstMatch
        XCTAssertTrue(allow.waitForExistence(timeout: 15)); allow.tap()
        XCTAssertTrue(app.staticTexts[env["SURFACE_GONE"] ?? "cargo test -p host"].waitForNonExistence(timeout: 10)); shot("answer-after")
    }
    /// Notifications as iOS draws them; `simctl push` sends them while this waits (it watches for alerts.go).
    @MainActor func testAlerts() async throws {
        start(); sleep(6)
        let ask = app.buttons["alerts.allow"].firstMatch
        if ask.waitForExistence(timeout: 6) { ask.tap(); sleep(1); allowAlerts() }
        XCUIDevice.shared.press(.home); sleep(1); lockButton(); sleep(2)
        try "go".write(toFile: env["SURFACE_SHOTS"]! + "/alerts.go", atomically: true, encoding: .utf8)
        sleep(14); lockButton(); sleep(2); shot("alerts-lock")
        board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.75)).press(forDuration: 0.05, thenDragTo: board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35))); sleep(2); shot("alerts-center")
        XCUIDevice.shared.press(.home); sleep(1); XCUIDevice.shared.press(.home); sleep(1) // a phone left locked opens no app
    }
    /// A banner pulled down on the Home Screen: the request and its buttons. The runner sends SURFACE_TAG's notification when alerts.go appears.
    @MainActor func testBanner() async throws {
        start(); sleep(5); XCUIDevice.shared.press(.home); sleep(2)
        try "go".write(toFile: env["SURFACE_SHOTS"]! + "/alerts.go", atomically: true, encoding: .utf8)
        sleep(4); shot("banner-\(env["SURFACE_TAG"] ?? "ask")")
        board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.09)).press(forDuration: 0.1, thenDragTo: board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6))); sleep(2)
        shot("alerts-actions-\(env["SURFACE_TAG"] ?? "ask")")
        board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.95)).tap(); sleep(1); XCUIDevice.shared.press(.home); sleep(1)
    }
    /// The widgets, put on the Home Screen by hand as a person does, one kind after another.
    @MainActor func testGallery() async throws {
        start(); sleep(6)
        XCUIDevice.shared.appearance = env["SURFACE_THEME"] == "dark" ? .dark : .light
        XCUIDevice.shared.press(.home); sleep(1); XCUIDevice.shared.press(.home); sleep(1)
        board.swipeLeft(); sleep(1)
        board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.72)).press(forDuration: 2.5); sleep(1)
        shot("gallery-0")
        let edit = board.buttons["Edit"].firstMatch
        if edit.waitForExistence(timeout: 3) { edit.tap(); sleep(1) }
        let add = board.buttons["Add Widget"].firstMatch
        XCTAssertTrue(add.waitForExistence(timeout: 4), board.debugDescription); add.tap(); sleep(2)
        let search = board.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 5)); search.tap(); search.typeText("Backplane"); sleep(2)
        shot("gallery-1")
        let hit = board.collectionViews.cells.matching(NSPredicate(format: "label CONTAINS 'Backplane'")).firstMatch
        if hit.exists { hit.tap() } else { board.staticTexts["Backplane"].firstMatch.tap() }
        sleep(2)
        for i in 2..<16 { shot("gallery-\(i)"); board.swipeLeft(); sleep(1) }
    }
    /// The car's own screen (a simulator with a CarPlay display). Each scene opens the app from the car's Home and lets BACKPLANE_CAR walk to one page.
    @MainActor func testCar() async throws {
        let car = XCUIApplication(bundleIdentifier: "com.apple.CarPlayApp")
        for scene in (env["SURFACE_SCENES"] ?? "tabs,needs,active,projects,review,risky,thread,talk").split(separator: ",").map(String.init) {
            start(["BACKPLANE_CAR": scene, "BACKPLANE_TALK_FAKE": scene == "talk" ? "How is the watch board going?" : ""], lang: env["SURFACE_LANG"] ?? "en")
            let icon = car.icons["Backplane"].firstMatch
            guard icon.waitForExistence(timeout: 8) else { XCTFail("no Backplane in the car\n" + car.debugDescription); return }
            icon.tap(); sleep(scene == "talk" ? 3 : 6)
            carShot("car-\(scene)")
            if scene == "talk" { sleep(4); carShot("car-talk-2"); sleep(6); carShot("car-talk-3") }
        }
    }
    @MainActor private func carShot(_ name: String) {
        guard XCUIScreen.screens.count > 1, let s = XCUIScreen.screens.last else { XCTFail("no car display"); return }
        do { try s.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: env["SURFACE_SHOTS"]!).appendingPathComponent(name + ".png")) } catch { XCTFail("\(name): \(error)") }
    }
    /// Widgets that stay on the Home Screen, drawn by iOS from the hub's own answer: SURFACE_ADD names gallery pages by position.
    @MainActor func testHome() async throws {
        start(); sleep(6)
        XCUIDevice.shared.appearance = env["SURFACE_THEME"] == "dark" ? .dark : .light
        if env["SURFACE_ADD"] == "" { XCUIDevice.shared.press(.home); sleep(1); XCUIDevice.shared.press(.home); sleep(1); board.swipeLeft(); sleep(1) }
        for page in (env["SURFACE_ADD"] ?? "1,6").split(separator: ",").compactMap({ Int($0) }) {
            XCUIDevice.shared.press(.home); sleep(1); XCUIDevice.shared.press(.home); sleep(1)
            board.swipeLeft(); sleep(1)
            board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.78)).press(forDuration: 2.5); sleep(1)
            board.buttons["Edit"].firstMatch.tap(); sleep(1); board.buttons["Add Widget"].firstMatch.tap(); sleep(2)
            let search = board.searchFields.firstMatch; search.tap(); search.typeText("Backplane"); sleep(2)
            board.collectionViews.cells.matching(NSPredicate(format: "label CONTAINS 'Backplane'")).firstMatch.tap(); sleep(2)
            for _ in 0..<page { board.swipeLeft(); usleep(700_000) }
            board.buttons.matching(NSPredicate(format: "label CONTAINS 'Add Widget'")).firstMatch.tap(); sleep(2)
            XCUIDevice.shared.press(.home); sleep(2)
        }
        sleep(env["SURFACE_AGE"] == nil ? 4 : 28); shot("home-widgets-\(env["SURFACE_TAG"] ?? "light")")
        // tick a checklist's row on the Home Screen: iOS runs the intent, the hub keeps it, and the widget draws what the hub then says
        if let row = env["SURFACE_CHECK"] {
            let b = board.buttons.matching(NSPredicate(format: "label CONTAINS %@", row)).firstMatch
            if b.waitForExistence(timeout: 5) { b.tap(); sleep(5); shot("home-widgets-\(env["SURFACE_TAG"] ?? "light")-checked") } else { XCTFail("no row " + row) }
        }
    }
    /// The menu on the app's icon, and each of its four entries with the app closed (cold) and running (warm).
    @MainActor func testMenu() async throws {
        let tag = env["SURFACE_TAG"] ?? "live"
        start(); sleep(8)
        @MainActor func open() -> XCUIElement {
            XCUIDevice.shared.press(.home); sleep(2); XCUIDevice.shared.press(.home); sleep(2)
            let icon = board.icons["Backplane"].firstMatch
            if !icon.waitForExistence(timeout: 4) || !icon.isHittable { board.swipeLeft(); sleep(2) }
            icon.press(forDuration: 1.3); sleep(1); return icon
        }
        _ = open(); shot("menu-\(tag)")
        guard env["SURFACE_PRESS"] != "0" else { return }
        board.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.04)).tap(); sleep(1)
        // by place: XCTest waits a minute for each question about a menu over the Home Screen. The picture of the menu is beside these
        let entries: [(String, String, CGFloat)] = [("Talk to Bub", "surface.talk.close", 352), ("New thread", "data.thread.new.text", 394), ("Needs you", "surface.needs.page", 442), ("Resume last project", "data.project.page.", 502)]
        for cold in [true, false] {
            for (title, there, place) in entries where env["SURFACE_ONLY"].map({ "\(cold ? "cold" : "warm") \(title)".lowercased().hasPrefix($0) }) ?? true {
                app.launchArguments = []; app.launchEnvironment = [:]
                if cold { app.terminate(); sleep(1) }
                _ = open()
                board.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 250, dy: place)).tap()
                _ = app.wait(for: .runningForeground, timeout: 10)
                if there.hasPrefix("surface.talk") { allowAlerts() }
                let ok = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", there)).firstMatch.waitForExistence(timeout: 15)
                sleep(2); shot("menu-\(cold ? "cold" : "warm")-\(title.split(separator: " ")[0].lowercased())")
                XCTAssertTrue(ok, "\(title), \(cold ? "cold" : "warm"): \(there) did not come")
            }
        }
    }
    /// Share to Backplane out of Safari: SURFACE_URL is a page or a PDF, SURFACE_TO the kind of destination, SURFACE_WORDS the message.
    @MainActor func testShare() async throws {
        let tag = env["SURFACE_TAG"] ?? "url", url = env["SURFACE_URL"] ?? ""
        if env["SURFACE_FRESH"] != "0" { start(); sleep(7) }
        let web = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari"); web.launch(); sleep(2)
        for t in ["Continue", "Not Now", "Done"] where web.buttons[t].exists { web.buttons[t].firstMatch.tap(); sleep(1) }
        let bar = web.textFields.firstMatch; XCTAssertTrue(bar.waitForExistence(timeout: 8)); bar.tap(); sleep(1)
        web.typeText(url + "\n"); sleep(6); shot("share-\(tag)-page")
        let press = web.buttons.matching(NSPredicate(format: "identifier == 'ShareButton' OR label BEGINSWITH 'Share'")).firstMatch
        for _ in 0..<2 where !press.exists { // a first-time tip may take the first tap
            web.coordinate(withNormalizedOffset: CGVector(dx: 0.84, dy: 0.932)).tap(); sleep(3)
        }
        XCTAssertTrue(press.waitForExistence(timeout: 5), web.debugDescription); press.tap(); sleep(3); shot("share-\(tag)-sheet")
        let us = web.cells.matching(NSPredicate(format: "label CONTAINS 'Backplane'")).firstMatch
        if !us.waitForExistence(timeout: 4), web.cells["More"].firstMatch.exists { web.cells["More"].firstMatch.tap(); sleep(3); shot("share-\(tag)-more") }
        XCTAssertTrue(us.waitForExistence(timeout: 6), web.debugDescription); us.tap()
        let send = web.buttons["share.send"].firstMatch
        XCTAssertTrue(send.waitForExistence(timeout: 20), web.debugDescription); sleep(2); shot("share-\(tag)-compose")
        if let to = env["SURFACE_TO"] {
            web.buttons["share.target"].firstMatch.tap(); sleep(2); shot("share-\(tag)-to")
            let row = web.buttons["share.to." + to].firstMatch
            for _ in 0..<4 where !row.exists || !row.isHittable { web.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8)).press(forDuration: 0.05, thenDragTo: web.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.4))); sleep(1) }
            if to == "project" { shot("share-\(tag)-to2") }
            row.tap(); sleep(2)
        }
        if let words = env["SURFACE_WORDS"] { let f = web.descendants(matching: .any)["share.words"].firstMatch; f.tap(); sleep(1); web.typeText(words); sleep(1) }
        shot("share-\(tag)-ready")
        // the hub is stopped here by whoever runs this, when a failure is wanted
        if env["SURFACE_BREAK"] != nil { try "go".write(toFile: env["SURFACE_SHOTS"]! + "/share.break", atomically: true, encoding: .utf8); sleep(5) }
        send.tap()
        for i in 0..<6 { usleep(250_000); if web.descendants(matching: .any)["share.progress"].firstMatch.exists { shot("share-\(tag)-sending"); break }; _ = i }
        if env["SURFACE_BREAK"] != nil {
            XCTAssertTrue(web.descendants(matching: .any)["share.failed"].firstMatch.waitForExistence(timeout: 80), web.debugDescription); shot("share-\(tag)-error")
            try "back".write(toFile: env["SURFACE_SHOTS"]! + "/share.back", atomically: true, encoding: .utf8); sleep(12); send.tap()
        }
        let done = web.descendants(matching: .any)["share.sent"].firstMatch.waitForExistence(timeout: 90); shot("share-\(tag)-sent")
        XCTAssertTrue(done, web.debugDescription)
    }
    /// Settings › Focus › Work › Backplane, set by hand, then each surface with the Focus on.
    @MainActor func testFocus() async throws {
        start(); sleep(7)
        let s = XCUIApplication(bundleIdentifier: "com.apple.Preferences"); s.terminate(); s.launch(); sleep(2)
        let row = s.descendants(matching: .any).matching(NSPredicate(format: "label == 'Focus'")).firstMatch
        for _ in 0..<6 where !row.exists || !row.isHittable { s.swipeUp(); sleep(1) }
        guard row.exists else { shot("focus-0"); XCTFail("no Focus in Settings\n" + s.debugDescription); return }
        row.tap(); sleep(2); shot("focus-1")
        for name in (env["SURFACE_TAPS"] ?? "Work,Add Filter,Backplane").split(separator: ",").map(String.init) {
            let b = s.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS[c] %@", name)).firstMatch
            for _ in 0..<5 where !b.exists || !b.isHittable { s.swipeUp(); sleep(1) }
            guard b.exists else { shot("focus-missing"); XCTFail("no \(name)\n" + s.debugDescription); return }
            b.tap(); sleep(3); shot("focus-" + name.split(separator: " ")[0].lowercased())
        }
        print(s.debugDescription)
    }
    /// The same intent as an action in a shortcut made by hand: what it answers with, words and picture.
    @MainActor func testAction() async throws {
        start(); sleep(5)
        let s = XCUIApplication(bundleIdentifier: "com.apple.shortcuts"); s.terminate(); s.launch(); sleep(3)
        for t in ["Continue", "Get Started", "OK"] where s.buttons[t].exists { s.buttons[t].tap(); sleep(1) }
        s.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.097)).tap(); sleep(3); shot("action-0")
        let f = s.searchFields.firstMatch
        guard f.waitForExistence(timeout: 5) else { XCTFail(s.debugDescription); return }
        f.tap(); sleep(1); s.typeText(env["SURFACE_ACTION"] ?? "Check agent status"); sleep(3); shot("action-1")
        let hit = s.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS[c] %@ AND NOT (elementType == 49 OR elementType == 45)", env["SURFACE_ACTION"] ?? "Check agent status")).firstMatch
        guard hit.waitForExistence(timeout: 5) else { XCTFail(s.debugDescription); return }
        hit.tap(); sleep(3); shot("action-2")
        s.coordinate(withNormalizedOffset: CGVector(dx: 0.845, dy: 0.937)).tap() // the play button
        for t in ["Allow", "Always Allow"] { let b = board.buttons[t].firstMatch; if b.waitForExistence(timeout: 2) { b.tap() } }
        sleep(5); shot("siri-\(env["SURFACE_TAG"] ?? "status")")
    }
    /// An App Shortcut run from the Shortcuts app: the snippet Siri shows too.
    @MainActor func testShortcut() async throws {
        start(); sleep(5)
        let s = XCUIApplication(bundleIdentifier: "com.apple.shortcuts"); s.launch(); sleep(3)
        for t in ["Continue", "Get Started"] where s.buttons[t].exists { s.buttons[t].tap(); sleep(1) }
        shot("shortcuts-0")
        for (n, name) in (env["SURFACE_SHORTCUTS"] ?? "Needs you,Status").split(separator: ",").map(String.init).enumerated() {
            let b = s.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS[c] %@", name)).firstMatch
            if b.waitForExistence(timeout: 3) { b.tap(); sleep(8); shot("siri-\(n)") } else { XCTFail("no shortcut \(name)\n" + s.debugDescription) }
            for t in ["Done", "Close"] where board.buttons[t].exists { board.buttons[t].tap() }
        }
    }
}
#endif
