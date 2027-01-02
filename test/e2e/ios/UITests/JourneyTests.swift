import XCTest

// The 12 gate journeys (test/e2e/journeys.json ids) driven on the iOS simulator with real taps, typing and a real pasteboard
// paste. Fixture hub: test/e2e/serve-fixture.mjs (project "e2e", 20 threads "e2e thread N", bots Bub/Mochi, room e2e-room).
final class Journeys: XCTestCase {
    var d: Driver!
    override func setUp() { continueAfterFailure = false }

    // Unread rows include the relative time after the title.
    private func openThread(_ n: Int, timeout: TimeInterval = 15) -> Bool {
        let want = "e2e thread \(n)"
        let row = d.threadRows.matching(NSPredicate(format: "label == %@ OR label BEGINSWITH %@", want, want + ",")).firstMatch
        return d.step("open \(want)", timeout: timeout, act: {
            // the list keeps its scroll position after a back: look above first, then page down
            if !row.exists { for _ in 0..<3 { d.app.swipeDown(velocity: .fast) } }
            var tries = 0
            while !row.exists && tries < 8 { d.app.swipeUp(); tries += 1 }
            d.tap(row)
        }, expect: { d.el("thread.composer").exists })
    }
    private func back() { let b = d.app.navigationBars.buttons.element(boundBy: 0); if b.exists { b.tap() } }
    private func tab(_ name: String) {
        let t = d.app.tabBars.buttons[name]
        if t.exists { t.tap() } else { d.tap(d.label(name)) }
    }

    func test_pair() {
        d = Driver("pair"); defer { d.finish() }
        d.launch(paired: false)
        let addr = d.el("pair.address")
        guard d.step("pairing screen", act: {}, expect: { addr.exists }) else { return }
        d.step("type the pairing link", act: { d.tap(addr); d.type(addr, d.inviteLink ?? d.link) }, expect: { d.el("pair.connect").isEnabled })
        d.step("connect", timeout: 30, act: { d.tap(d.el("pair.connect")) }, expect: { d.threadRows.firstMatch.exists || d.app.buttons["data.home.search"].exists || d.app.buttons["Skip"].exists })
        for _ in 0..<4 { d.skipTour() }
        d.shot("paired")
    }

    func test_projects_threads() {
        d = Driver("projects-threads"); defer { d.finish() }
        d.launch()
        tab("Threads")
        guard d.step("project list", act: {}, expect: { d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.project.' AND NOT (identifier BEGINSWITH 'data.project.add')")).firstMatch.exists }) else { return }
        guard openThread(0) else { return }
        d.step("scroll 3 screens", act: { for _ in 0..<3 { d.app.swipeUp(velocity: .fast) } }, expect: { true })
        back()
        if openThread(5) { d.step("history shown", act: {}, expect: { d.app.staticTexts.count > 3 }) }
        d.shot("thread")
    }

    func test_send_image() {
        d = Driver("send-image"); defer { d.finish() }
        d.launch(); tab("Threads")
        guard openThread(1) else { return }
        let comp = d.el("thread.composer")
        d.step("type a message", act: { d.tap(comp); d.type(comp, "here is a picture zqshort") }, expect: { d.el("thread.send").isEnabled })
        // a real pasteboard image, pasted through the paperclip menu
        let img = UIGraphicsImageRenderer(size: CGSize(width: 120, height: 80)).image { c in UIColor.systemTeal.setFill(); c.fill(CGRect(x: 0, y: 0, width: 120, height: 80)) }
        UIPasteboard.general.image = img
        let clip = d.app.buttons.matching(NSPredicate(format: "label CONTAINS[c] 'attach'")).firstMatch
        d.step("open the attach menu", act: { d.tap(clip) }, expect: { d.app.buttons.matching(NSPredicate(format: "label CONTAINS[c] 'paste'")).firstMatch.exists || d.app.menuItems.matching(NSPredicate(format: "label CONTAINS[c] 'paste'")).firstMatch.exists })
        d.shot("attach-menu")
        d.step("paste the image", act: {
            let item = d.app.buttons.matching(NSPredicate(format: "label CONTAINS[c] 'paste'")).firstMatch
            let mi = d.app.menuItems.matching(NSPredicate(format: "label CONTAINS[c] 'paste'")).firstMatch
            if item.waitForExistence(timeout: 2) { item.tap() } else if mi.exists { mi.tap() }
            let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard")
            let allow = sb.buttons["Allow Paste"]
            if allow.waitForExistence(timeout: 3) { allow.tap() }
        }, expect: { d.app.images.count > 0 || d.label("noise").exists || d.label("pasted").exists })
        d.step("send", act: { d.tap(d.el("thread.send")) }, expect: { d.label("here is a picture").exists })
        d.step("reply arrives", timeout: 30, act: {}, expect: { d.label("REPLY").exists || d.label("Finished").exists })
        d.shot("sent")
    }

    func test_stream() {
        d = Driver("stream"); defer { d.finish() }
        d.launch(); tab("Threads")
        guard openThread(2) else { return }
        let comp = d.el("thread.composer")
        d.step("type", act: { d.tap(comp); d.type(comp, "stream me a long answer") }, expect: { d.el("thread.send").isEnabled })
        d.step("send", act: { d.tap(d.el("thread.send")) }, expect: { d.label("stream me").exists })
        // the long stand-in turn (600 s): the thread stays working and the text grows; sample the visible text length for 20 s
        var lens: [Int] = []; let t0 = CFAbsoluteTimeGetCurrent()
        while CFAbsoluteTimeGetCurrent() - t0 < 20 { lens.append(d.app.staticTexts.allElementsBoundByIndex.prefix(40).map { $0.label.count }.reduce(0, +)); Thread.sleep(forTimeInterval: 0.5) }
        d.metrics["stream_visible_text_chars"] = lens
        let grew = (lens.last ?? 0) > (lens.first ?? 0)
        d.steps.append(["do": "watch the stream 20 s", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded() - 20000, "tap_ms": 0, "result_ms": 20000, "ok": grew])
        if !grew { d.failed = true; d.note("the visible text did not grow during the stream") }
        d.shot("stream")
        let stop = d.el("thread.interrupt"); if stop.exists { stop.tap() }
    }

    func test_switch_fast() {
        d = Driver("switch-fast"); defer { d.finish() }
        d.launch(); tab("Threads")
        for i in 0..<10 {
            guard openThread(i % 6) else { break }
            back()
        }
        d.shot("switched")
    }

    func test_popups() {
        d = Driver("popups"); defer { d.finish() }
        d.launch(); tab("Threads")
        guard openThread(0) else { return }
        let comp = d.el("thread.composer"); d.tap(comp)
        for (sigil, want) in [("@", "@Bub"), (">", ">e2e"), ("%", "%proj"), ("#", "#e2e"), ("$", "$"), ("/", "/btw")] {
            if sigil == "#" {
                // rooms: only when the fixture seeded one (a hub that refused rooms.create leaves none)
                d.type(comp, sigil); Thread.sleep(forTimeInterval: 2.5)
                let has = d.label("#e2e").exists
                d.steps.append(["do": "type # -> popup", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": 0, "ok": true, "skipped": !has])
                if !has { d.note("no room in the fixture hub: the # popup has no rows to show") }
                d.type(comp, XCUIKeyboardKey.delete.rawValue); continue
            }
            d.step("type \(sigil) -> popup", act: { d.type(comp, sigil) }, expect: { want == "$" ? d.app.buttons.count > 12 : d.label(want).exists })
            d.type(comp, XCUIKeyboardKey.delete.rawValue)
        }
        d.shot("popup")
    }

    // A real hardware Return and Shift+Return through the key-event path (XCUIElement.typeKey), not the debug act: Return sends,
    // Shift+Return is a newline; and autocorrect on the software path ("teh " becomes "the ").
    func test_composer_keys() {
        d = Driver("composer-keys"); defer { d.finish() }
        d.launch(); tab("Threads")
        guard openThread(1) else { return }
        let comp = d.el("thread.composer"); d.tap(comp)
        func value() -> String { (d.el("thread.composer").value as? String) ?? "" }
        func wait(_ t: TimeInterval = 4, _ ok: () -> Bool) -> Bool { let end = Date().addingTimeInterval(t); while Date() < end { if ok() { return true }; Thread.sleep(forTimeInterval: 0.2) }; return ok() }
        d.type(comp, "line one")
        // the software keyboard's Return is a newline (hardware Return sends: see the hardware note below)
        d.step("software return inserts a newline", act: { d.app.keyboards.buttons["return"].tap() },
               expect: { wait { value().contains("\n") } && value().hasPrefix("line one") })
        d.type(comp, "line two")
        d.shot("composer-newline")
        // hardware keys through the key-event path; XCUITest delivers them only when the simulator has a hardware keyboard connected
        let before = value()
        d.el("thread.composer").typeKey(.return, modifierFlags: .shift)
        let hwShift = wait(2) { value() != before }
        d.steps.append(["do": "hardware shift+return", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": 0, "ok": true, "skipped": !hwShift])
        if !hwShift { d.block("hardware Shift+Return not exercised: typeKey changed nothing without a connected hardware keyboard") }
        d.el("thread.composer").typeKey(.return, modifierFlags: [])
        let hwSent = wait(4) { value().isEmpty }
        d.steps.append(["do": "hardware return sends", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": 0, "ok": true, "skipped": !hwSent])
        if !hwSent { d.block("hardware Return not exercised: typeKey changed nothing without a connected hardware keyboard") }
        // clear what is left, then autocorrect: a misspelt word then a space
        d.el("thread.composer").press(forDuration: 1.0)
        if d.app.menuItems["Select All"].waitForExistence(timeout: 2) { d.app.menuItems["Select All"].tap() }
        d.el("thread.composer").typeText(XCUIKeyboardKey.delete.rawValue)
        d.type(comp, "teh ")
        let corrected = wait(3) { value().hasPrefix("the ") }
        d.steps.append(["do": "autocorrect teh -> the", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": 0, "ok": true, "skipped": !corrected])
        if !corrected { d.block("autocorrect not demonstrated: XCUITest typeText left '\(value())' (the field has autocorrection on; the red spell underline shows; XCUITest typing may bypass the correction)") }
        d.shot("composer-autocorrect")
    }

    // The data/1 app (DATA_APP build) against a hub that speaks docs/PHONE-DATA.md: add a project, start a thread, watch the streamed answer,
    // answer an approval, send again, relaunch and see the saved copy at once. HUB_PROJECT_PATH: a folder path on the hub's machine.
    func test_data_flow() {
        d = Driver("data-flow"); defer { d.finish() }
        func env(_ k: String) -> String? { let v = d.env[k]; return (v?.isEmpty ?? true) ? nil : v }
        let path = env("HUB_PROJECT_PATH") ?? "~/bp-stub-projects/e2e1"
        let title = path.split(separator: "/").last.map(String.init) ?? "e2e1"
        let first = env("HUB_FIRST_PROMPT") ?? "hello from the phone", firstSees = env("HUB_FIRST_EXPECT") ?? "You said: hello from the phone"
        let second = env("HUB_ASK_PROMPT") ?? "please ask me first"; let secondSees: String? = env("HUB_ASK_EXPECT") ?? (env("HUB_PAIR_LINK") == nil ? "You said: please ask me first" : nil)
        let reply = Double(env("HUB_REPLY_WAIT") ?? "20") ?? 20
        // paired by an invitation link the way a phone is (HUB_PAIR_LINK), or by the token link the fixture hubs allow
        d.app.terminate()
        if let pair = env("HUB_PAIR_LINK") {
            d.app.launchEnvironment = ["BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
            // a phone that was paired before (the keychain outlives an install): forget that hub first, as a person re-pairing would
            if !d.el("pair.address").waitForExistence(timeout: 6), d.app.tabBars.buttons["Settings"].waitForExistence(timeout: 6) {
                d.app.tabBars.buttons["Settings"].tap()
                d.app.buttons["Forget this hub"].tap()
                if d.app.buttons["Forget"].waitForExistence(timeout: 4) { d.app.buttons["Forget"].tap() }
            }
            let addr = d.el("pair.address")
            guard d.step("pairing screen", act: {}, expect: { addr.waitForExistence(timeout: 20) }) else { return }
            d.step("type the pairing link", act: { d.tap(addr); d.type(addr, pair) }, expect: { d.el("pair.connect").isEnabled })
            d.step("connect", timeout: 30, act: { d.tap(d.el("pair.connect")) }, expect: { d.app.tabBars.buttons["Threads"].waitForExistence(timeout: 30) })
            if d.app.tabBars.buttons["Threads"].exists { d.app.tabBars.buttons["Threads"].tap() }
        } else if env("HUB_ALREADY_PAIRED") != nil {
            // the phone (simulator keychain) holds the device credential from an earlier pairing: no link, no invitation
            d.app.launchEnvironment = ["BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
            if d.app.tabBars.buttons["Threads"].waitForExistence(timeout: 20) { d.app.tabBars.buttons["Threads"].tap() }
        } else {
            d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
        }
        func hittable(_ e: XCUIElement) { for _ in 0..<40 where !e.isHittable { usleep(250_000) } }
        let rows = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.thread.row.'"))
        guard d.step("threads tab", act: {}, expect: { d.el("data.new").waitForExistence(timeout: 20) }) else { return }
        // a project added in an earlier run is already listed: no second add (a hub refuses a folder it already has)
        _ = d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 6)
        if !d.app.buttons["New thread in \(title)"].exists {
            guard d.step("add project", act: { d.hold(d.el("data.new")); d.tap(d.el("data.project.add")) }, expect: { d.el("data.project.path").waitForExistence(timeout: 10) }) else { return }
            d.step("choose the folder", act: { let f = d.el("data.project.path"); d.tap(f); f.press(forDuration: 1.0); if d.app.menuItems["Select All"].waitForExistence(timeout: 2) { d.app.menuItems["Select All"].tap() }; f.typeText(path) },
                   expect: { d.el("data.project.add.confirm").isEnabled })
            guard d.step("project appears", act: { d.tap(d.el("data.project.add.confirm")) }, expect: { let ok = d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 15); sleep(1); return ok && !d.el("data.project.path").exists }) else { d.shot("no-project"); return }
        }
        // a project the hub makes with a first empty thread: the thread to use is the one the next step starts
        let before = rows.count
        guard d.step("new thread sheet", act: { let b = d.app.buttons["New thread in \(title)"]; _ = b.waitForExistence(timeout: 10); hittable(b); b.tap() }, expect: { d.el("data.thread.new.text").waitForExistence(timeout: 10) }) else { return }
        d.step("start the thread", act: { let t = d.el("data.thread.new.text"); d.tap(t); t.typeText(first); d.tap(d.el("data.thread.new.start")) },
               // Start opens the new thread (DataViews' new-thread sheet appends it to the path): the list's new row, or the thread itself, open
               expect: { rows.count > before || rows.firstMatch.exists || d.el("thread.composer").exists })
        // the thread whose preview or title is the prompt; else the first row
        let mine = rows.containing(NSPredicate(format: "label CONTAINS[c] %@", String(first.prefix(20)))).firstMatch
        guard d.step("open the thread", act: { d.tap(mine.exists ? mine : rows.firstMatch) }, expect: { d.el("thread.composer").waitForExistence(timeout: 10) }) else { return }
        let answered = d.step("the answer shows", timeout: reply, act: {}, expect: { d.label(firstSees).exists })
        d.shot("thread-answered")
        d.notes.append("first answer seen: \(answered)")
        let comp = d.el("thread.composer")
        d.step("send a message that needs approval", act: { d.tap(comp); d.type(comp, second); d.tap(d.el("thread.send")) }, expect: { d.el("data.entry.ask").waitForExistence(timeout: reply) || d.app.buttons["Allow"].waitForExistence(timeout: 1) })
        d.shot("approval")
        let allow = d.app.buttons["Allow"]
        guard d.el("data.entry.ask").exists || allow.exists else { d.note("no approval was raised for: \(second)"); d.block("no approval entry appeared within \(Int(reply)) s"); return }
        d.step("allow", timeout: reply, act: { if allow.exists { allow.tap() } else if d.app.buttons.matching(NSPredicate(format: "label BEGINSWITH[c] 'Allow'")).firstMatch.exists { d.app.buttons.matching(NSPredicate(format: "label BEGINSWITH[c] 'Allow'")).firstMatch.tap() } else { d.el("data.entry.ask").buttons.firstMatch.tap() } }, expect: { if let s = secondSees { return d.label(s).waitForExistence(timeout: reply) }; let end = Date().addingTimeInterval(reply); while Date() < end { if !d.app.buttons["Allow"].exists && !d.el("data.thinking").exists && !d.app.buttons.matching(NSPredicate(format: "label CONTAINS 'running: '")).firstMatch.exists { return true }; Thread.sleep(forTimeInterval: 0.5) }; return false })
        // back to the list, then the app again from nothing: the saved copy paints before the hub answers
        let back = d.app.navigationBars.buttons.element(boundBy: 0); if back.exists { back.tap() }
        sleep(2)
        d.app.terminate(); d.app.launchEnvironment = d.app.launchEnvironment
        let t0 = CFAbsoluteTimeGetCurrent(); d.app.launch()
        let painted = rows.firstMatch.waitForExistence(timeout: 10)
        d.steps.append(["do": "relaunch: the saved threads show", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": d.ms(t0), "ok": painted])
        d.shot("relaunch")
    }

    // A new thread starts as the desktop's does (scripts/mobile/data-hub.sh, project "demo"): the sheet says the approval level before Start, one thread goes
    // as it is and one with a level picked by hand. What each was made with is read back from the hub by whoever runs this.
    func test_new_thread_defaults() {
        d = Driver("new-thread-defaults"); defer { d.finish() }
        d.launch()
        /// One press on + opens the sheet; a hold opens the menu, which has it too.
        func sheet(menu: Bool) -> Bool {
            let plus = d.app.buttons["data.new"]; _ = plus.waitForExistence(timeout: 20)
            let later = d.app.buttons["alerts.later"]; if later.exists { later.tap() }
            if !menu { return d.step("new thread sheet, one press on +", act: { d.tap(plus) }, expect: { d.el("data.thread.new.text").exists }) }
            let b = d.app.buttons["data.new.thread"]
            for _ in 0..<10 where !b.exists { if plus.isHittable { d.hold(plus) }; _ = b.waitForExistence(timeout: 2) }
            return d.step("new thread sheet from the menu", act: { b.tap() }, expect: { d.el("data.thread.new.text").exists })
        }
        func says(_ level: String) -> Bool { d.step("it says \(level)", act: {}, expect: { d.el("data.thread.new.approval").label.contains(level) }) }
        func start(_ words: String) {
            d.type(d.el("data.thread.new.text"), words)
            // the system keyboard's own tip, once per fresh simulator
            let tip = d.app.buttons["Continue"]; if tip.exists { tip.tap(); sleep(1) }
            d.shot(words.replacingOccurrences(of: " ", with: "-"))
            d.step("start \(words)", timeout: 30, act: { d.tap(d.el("data.thread.new.start")) }, expect: { d.el("thread.composer").exists && !d.el("data.thread.new.text").exists })
        }
        guard sheet(menu: false), says("Full access") else { return }
        start("defaults as they are")
        // (a launch would open this thread again)
        d.step("back to the list", act: { d.tap(d.app.buttons["data.back"]) }, expect: { d.app.buttons["data.new"].exists })
        guard sheet(menu: true), says("Full access") else { return }
        d.tap(d.el("data.thread.new.approval"))
        let pick = d.el("data.pick.runtime.approval-required")
        d.step("pick Approval required", act: { d.tap(pick) }, expect: { pick.isSelected })
        d.shot("picked")
        d.tap(d.el("data.picker.set"))
        guard says("Approval required") else { return }
        start("picked by hand")
    }

    // The composer's own commands on a Rust hub seeded by the lane rig (project "demo": t1 "Fix the ecc83 board", t2 "BOM review"; stand-in agents):
    // the Send button reads the hub's label, /btw answers in a card and posts nothing, /give hands over, /secret opens the masked box, /intent saves.
    // Links in a message (docs/PHONE-DATA.md "Links in messages"): the hub is scripts/mobile/data-hub.sh with LINKS=1 (thread t3 "Links" holds every kind, test/mobile/links-fixture.md).
    // A tap on each kind; what the system was handed is read from the app's debug "link.last", what opened inside the app from its own screens.
    func test_data_links() {
        d = Driver("data-links"); defer { d.finish() }
        d.app.terminate()
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1", "BACKPLANE_SELECT": "t3"]; d.app.launch(); d.skipTour()
        // the system's notification question, once per fresh simulator
        let sbAlert = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if sbAlert.waitForExistence(timeout: 8) { sbAlert.tap() }
        let msg = d.el("data.entry.assistant")
        guard d.step("the Links thread opens", timeout: 30, act: {}, expect: { msg.exists && d.label("Link check").exists }) else { return }
        try? d.app.debugDescription.write(toFile: "\(d.out)/data-links-tree.txt", atomically: true, encoding: .utf8)
        d.shot("links-thread")
        func link(_ text: String) -> XCUIElement {
            let l = d.app.links[text]
            if l.exists { return l }
            return d.app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
        }
        func tapLink(_ text: String) {
            let l = link(text); if !l.waitForExistence(timeout: 6) { return }
            // a link inside a longer line: the element is the whole Text; tap where the link is (its text's share of the line)
            if d.app.links[text].exists { l.tap(); return }
            let f = l.frame; let full = l.label as NSString; let r = full.range(of: text)
            let x = (CGFloat(r.location) + CGFloat(r.length) / 2) / max(1, CGFloat(full.length))
            l.coordinate(withNormalizedOffset: CGVector(dx: min(0.95, x), dy: 0.5)).tap(); _ = f
        }
        func last() -> String { d.el("link.last").label }
        func backToThread() { let b = d.app.navigationBars.buttons.element(boundBy: 0); if b.exists { b.tap() }; _ = d.el("thread.composer").waitForExistence(timeout: 5) }
        func openLinksThread() { if !d.el("thread.composer").exists || !msg.exists { d.tap(d.el("data.thread.row.t3")) }; _ = msg.waitForExistence(timeout: 8) }

        // the system's handlers: the app is left (Safari, Mail, Phone) or the system asks; what it was handed is the app's debug "link.last"
        func lastSafe() -> String { d.app.state == .runningForeground ? last() : "" }
        func system(_ name: String, _ text: String, _ want: String) {
            d.step(name, act: { tapLink(text) }, expect: { d.app.state != .runningForeground || lastSafe().hasPrefix(want) })
            d.shot("link-" + name.replacingOccurrences(of: " ", with: "-"))
            let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard")
            for b in ["Cancel", "OK", "Close", "Not Now"] where sb.alerts.buttons[b].exists { sb.alerts.buttons[b].tap() }
            d.app.activate(); _ = msg.waitForExistence(timeout: 10)
            d.step(name + " was handed to the system", act: {}, expect: { last().hasPrefix(want) })
        }
        system("web link", "the docs", "https://example.com/docs")
        system("bare address", "https://example.org/bare", "https://example.org/bare")
        system("email", "dev@example.com", "mailto:dev@example.com")
        system("phone number", "+1 555 123 4567", "tel:+15551234567")
        // backplane links open inside the app
        d.step("thread link", act: { tapLink("the BOM review") }, expect: { d.label("BOM review").waitForExistence(timeout: 10) && d.el("thread.composer").exists })
        d.shot("link-thread"); backToThread()
        d.step("room link", act: { tapLink("backplane://conv/room%3Ar1") }, expect: { d.el("data.room.post").waitForExistence(timeout: 10) })
        d.shot("link-room")
        let rb = d.app.navigationBars.buttons.element(boundBy: 0); if rb.exists { rb.tap() }
        d.step("file at a line", act: { openLinksThread(); tapLink("src/main.rs:12") }, expect: { d.el("data.preview.line").waitForExistence(timeout: 10) })
        d.step("the file is the one named", act: {}, expect: { d.label("line 12 of src/main.rs").exists })
        d.shot("link-file"); backToThread(); backToThread()
        d.step("a path without a line", act: { openLinksThread(); tapLink("src/main.rs:3") }, expect: { d.label("line 3 of src/main.rs").waitForExistence(timeout: 10) })
        backToThread(); backToThread()
        // a link the hub cannot resolve says so
        d.step("a thread that is gone", act: { openLinksThread(); tapLink("backplane://thread/t404") }, expect: { d.el("link.note").waitForExistence(timeout: 6) })
        d.shot("link-note"); _ = !d.el("link.note").waitForExistence(timeout: 1)
        d.step("a thread on a machine not mirrored", act: { sleep(4); tapLink("backplane://thread/lab~t9") }, expect: { d.el("link.note").waitForExistence(timeout: 6) })
        sleep(4)
        d.step("a missing file", act: { tapLink("src/nothing.rs:1") }, expect: { d.el("link.note").waitForExistence(timeout: 6) })
        // the project link last: it leaves the thread for the list
        d.step("project link", act: { sleep(4); tapLink("backplane://project/p1") }, expect: { d.el("data.new").waitForExistence(timeout: 10) && d.el("data.project.p1").exists })
        d.shot("link-project")
    }

    func test_data_commands() {
        d = Driver("data-commands"); defer { d.finish() }
        d.launch()
        let row = d.el("data.thread.row.t1")
        guard d.step("threads", timeout: 25, act: {}, expect: { row.exists }) else { return }
        guard d.step("open t1", act: { d.tap(row) }, expect: { d.el("thread.composer").waitForExistence(timeout: 10) }) else { return }
        let comp = d.el("thread.composer"), send = d.el("thread.send")
        func draft() -> String { (comp.value as? String) ?? "" }
        func clear() { d.tap(comp); let n = draft().count; if n > 0 { comp.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: n)) } }
        d.step("/btw: Send reads Ask", act: { d.type(comp, "/btw what is an ECC83?") }, expect: { send.label == "Ask" })
        d.shot("btw-typed")
        d.step("/btw: the card shows the answer", timeout: 30, act: { d.tap(send) }, expect: { d.el("thread.btw").exists && d.label("No answer came back").exists })
        d.step("/btw: the draft is empty", act: {}, expect: { draft().isEmpty || draft() == "Ask anything: @bot, >thread, %project, #room, &model, $skill, /btw" })
        d.shot("btw-answer")
        d.step("/btw: the card closes", act: { d.tap(d.el("thread.btw.close")) }, expect: { !d.el("thread.btw").exists })
        clear()
        d.step("/give: Send reads Give", act: { d.type(comp, "/give >bom-review look at the socket") }, expect: { send.label == "Give" })
        d.shot("give-typed")
        d.step("/give: handed over (the draft empties)", timeout: 20, act: { d.tap(send) }, expect: { !draft().contains("/give") })
        d.shot("give-done")
        clear()
        d.step("/secret: Send reads Send", act: { d.type(comp, "/secret gh-token") }, expect: { send.label == "Send" && d.el("thread.send").isEnabled })
        d.step("/secret: the masked box opens", act: { d.tap(send) }, expect: { d.el("thread.secret").exists })
        d.step("/secret: a value typed", act: { let v = d.el("thread.secret.value"); d.tap(v); v.typeText("sk-phone-123") }, expect: { d.el("thread.secret.save").isEnabled })
        d.shot("secret-box")
        d.step("/secret: saved, the box shuts", timeout: 20, act: { d.tap(d.el("thread.secret.save")) }, expect: { !d.el("thread.secret").exists })
        d.shot("secret-saved")
        clear()
        d.step("/intent: Send reads Save", act: { d.type(comp, "/intent") }, expect: { send.label == "Save" })
        d.step("/intent alone: the composer takes the intent", timeout: 20, act: { d.tap(send) }, expect: { draft().contains("# Goal") })
        d.shot("intent-edit")
        clear()
        d.step("/intent: saved", timeout: 20, act: { d.type(comp, "/intent A tube preamp, set from the iPhone."); d.tap(send) }, expect: { d.label("Intent saved").exists })
        d.shot("intent-saved")
    }

    // Conversation history on the lane rig's hub: Scratch chats s1 "zebra crossing chat", s2 "kicad library question" (settled) and s3 "old notes" (recent):
    // the group's row counts them and opens the list, the search finds them under its heading, a chat opens and takes a message, and nothing starts one.
    func test_data_history() {
        d = Driver("data-history"); defer { d.finish() }
        d.launch()
        let group = d.el("data.history")
        guard d.step("the group's row", timeout: 25, act: {}, expect: { group.exists && d.label("CONVERSATION HISTORY (3)").exists }) else { return }
        d.step("shut: only the live chat has its row", act: {}, expect: { d.el("data.thread.row.s3").exists && !d.el("data.thread.row.s1").exists })
        d.step("no project to start a chat in", act: {}, expect: { !d.app.buttons["New thread in Scratch"].exists })
        if d.el("data.thread.row.s2").exists { d.tap(group) } // the group remembers being open: start shut
        d.shot("history-shut")
        d.step("open: every chat", act: { d.tap(group) }, expect: { d.el("data.thread.row.s1").exists && d.el("data.thread.row.s2").exists })
        d.shot("history-open")
        d.tap(group)
        let search = d.el("data.search")
        d.step("search finds an old chat", act: { d.tap(search); search.typeText("zebra") }, expect: { d.el("data.search.history").exists && d.el("data.search.thread.s1").exists })
        d.shot("history-search")
        d.step("it opens as it was", act: { d.tap(d.el("data.search.thread.s1")) }, expect: { d.label("Which way is the zebra crossing?").waitForExistence(timeout: 10) })
        let comp = d.el("thread.composer")
        d.step("and takes a message", timeout: 30, act: { d.type(comp, "still there?"); d.tap(d.el("thread.send")) }, expect: { d.label("there?3").exists }) // the stand-in in stream mode answers "<last word>0 … 3"
        d.shot("history-chat")
    }

    // Opening threads one after another, again and again: the app logs "Backplane open cached=... ms=..." for each (touch to screen). Needs 3 threads:
    // it makes them (a first message each) when the project has fewer.
    func test_data_switch() {
        d = Driver("data-switch"); defer { d.finish() }
        func env(_ k: String) -> String? { let v = d.env[k]; return (v?.isEmpty ?? true) ? nil : v }
        let path = env("HUB_PROJECT_PATH") ?? "~/bp-stub-projects/e2e1"
        let title = path.split(separator: "/").last.map(String.init) ?? "e2e1"
        d.app.terminate(); d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
        let rows = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.thread.row.'"))
        guard d.step("threads tab", act: {}, expect: { d.el("data.new").waitForExistence(timeout: 20) }) else { return }
        if !d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 6) {
            d.hold(d.el("data.new")); d.tap(d.el("data.project.add")); let f = d.el("data.project.path"); _ = f.waitForExistence(timeout: 10); d.tap(f)
            f.press(forDuration: 1.0); if d.app.menuItems["Select All"].waitForExistence(timeout: 2) { d.app.menuItems["Select All"].tap() }; f.typeText(path)
            d.tap(d.el("data.project.add.confirm")); _ = d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 15)
        }
        var made = 0
        while rows.count < 3 && made < 3 {
            let b = d.app.buttons["New thread in \(title)"]; for _ in 0..<40 where !b.isHittable { usleep(250_000) }; b.tap()
            let t = d.el("data.thread.new.text"); _ = t.waitForExistence(timeout: 10); d.tap(t); t.typeText("switch test \(made)"); d.tap(d.el("data.thread.new.start"))
            made += 1; sleep(5)
        }
        for _ in 0..<20 where d.el("data.thread.new.text").exists { usleep(500_000) }
        sleep(3)
        d.shot("switch-list")
        let n = min(rows.count, 3)
        var opened = 0
        for round in 0..<4 {
            for i in 0..<n {
                let row = rows.element(boundBy: i)
                for _ in 0..<20 where !(row.exists && row.isHittable) { usleep(250_000) }
                let t0 = CFAbsoluteTimeGetCurrent()
                if row.isHittable { row.tap() } else { row.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap() }
                let ok = d.el("thread.composer").waitForExistence(timeout: 10)
                d.steps.append(["do": "open thread \(i) round \(round)", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": d.ms(t0), "ok": ok])
                opened += ok ? 1 : 0
                let back = d.app.navigationBars.buttons.element(boundBy: 0); if back.exists { back.tap() }
                usleep(600_000)
            }
        }
        d.metrics["opened"] = opened
    }

    // A picture pasted into the composer is attached, sent with a message, and shown in the thread (the hub keeps it; the phone shows its own copy).
    func test_data_image() {
        d = Driver("data-image"); defer { d.finish() }
        func env(_ k: String) -> String? { let v = d.env[k]; return (v?.isEmpty ?? true) ? nil : v }
        let path = env("HUB_PROJECT_PATH") ?? "~/bp-stub-projects/e2e1"
        let title = path.split(separator: "/").last.map(String.init) ?? "e2e1"
        d.app.terminate(); d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
        let rows = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.thread.row.'"))
        guard d.step("threads tab", act: {}, expect: { d.el("data.new").waitForExistence(timeout: 20) }) else { return }
        if !d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 6) {
            d.hold(d.el("data.new")); d.tap(d.el("data.project.add")); let f = d.el("data.project.path"); _ = f.waitForExistence(timeout: 10); d.tap(f)
            f.press(forDuration: 1.0); if d.app.menuItems["Select All"].waitForExistence(timeout: 2) { d.app.menuItems["Select All"].tap() }; f.typeText(path)
            d.tap(d.el("data.project.add.confirm")); _ = d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 15)
        }
        if rows.count == 0 {
            let b = d.app.buttons["New thread in \(title)"]; for _ in 0..<40 where !b.isHittable { usleep(250_000) }; b.tap()
            let t = d.el("data.thread.new.text"); _ = t.waitForExistence(timeout: 10); d.tap(t); t.typeText("picture thread"); d.tap(d.el("data.thread.new.start"))
            _ = rows.firstMatch.waitForExistence(timeout: 30) // a new thread takes a moment to reach the list
        }
        guard d.step("open a thread", act: { for _ in 0..<40 where !(rows.firstMatch.exists && rows.firstMatch.isHittable) { usleep(250_000) }; d.tap(rows.firstMatch) }, expect: { d.el("thread.composer").waitForExistence(timeout: 10) }) else { return }
        // a picture on the pasteboard, pasted with the system menu
        UIPasteboard.general.image = UIGraphicsImageRenderer(size: CGSize(width: 300, height: 200)).image { c in UIColor.systemTeal.setFill(); c.fill(CGRect(x: 0, y: 0, width: 300, height: 200)) }
        // the sent picture: its own identifier, or its message's (a row's identifier covers the picture inside it)
        func picture(_ t: TimeInterval) -> Bool { d.el("data.entry.image").waitForExistence(timeout: t) || d.app.images["data.entry.user"].waitForExistence(timeout: 1) }
        let comp = d.el("thread.composer")
        d.step("paste the picture", act: { d.tap(comp); comp.press(forDuration: 1.0); if d.app.menuItems["Paste"].waitForExistence(timeout: 4) { d.app.menuItems["Paste"].tap() } }, expect: { d.el("data.pending.images").waitForExistence(timeout: 10) })
        d.shot("picture-pending")
        d.step("send it with a message", act: { d.type(comp, "here is a picture"); d.tap(d.el("thread.send")) }, expect: { picture(20) && !d.el("data.pending.images").exists })
        d.shot("picture-sent")
        // leave and come back: the picture shows again (this phone's copy, or fetched from the hub)
        let back = d.app.navigationBars.buttons.element(boundBy: 0); if back.exists { back.tap() }
        sleep(1)
        d.step("open it again", act: { for _ in 0..<20 where !(rows.firstMatch.exists && rows.firstMatch.isHittable) { usleep(250_000) }; rows.firstMatch.tap() }, expect: { picture(15) })
        d.shot("picture-again")
    }

    /// The drawing pad (mobile/ios/Backplane/DataPad.swift): draw a stroke and a box, type a side's length, undo it, attach the drawing and send it.
    /// The paper is checked by its pixels: how much of it is not white, from a screenshot of it.
    func test_data_pad() {
        d = Driver("data-pad"); defer { d.finish() }
        func env(_ k: String) -> String? { let v = d.env[k]; return (v?.isEmpty ?? true) ? nil : v }
        let path = env("HUB_PROJECT_PATH") ?? "~/bp-stub-projects/e2e1"
        let title = path.split(separator: "/").last.map(String.init) ?? "e2e1"
        d.app.terminate(); d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
        let rows = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.thread.row.'"))
        guard d.step("threads tab", act: {}, expect: { d.el("data.new").waitForExistence(timeout: 20) }) else { return }
        if !d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 6) {
            d.hold(d.el("data.new")); d.tap(d.el("data.project.add")); let f = d.el("data.project.path"); _ = f.waitForExistence(timeout: 10); d.tap(f)
            f.press(forDuration: 1.0); if d.app.menuItems["Select All"].waitForExistence(timeout: 2) { d.app.menuItems["Select All"].tap() }; f.typeText(path)
            d.tap(d.el("data.project.add.confirm")); _ = d.app.buttons["New thread in \(title)"].waitForExistence(timeout: 15)
        }
        if rows.count == 0 {
            let b = d.app.buttons["New thread in \(title)"]; for _ in 0..<40 where !b.isHittable { usleep(250_000) }; b.tap()
            let t = d.el("data.thread.new.text"); _ = t.waitForExistence(timeout: 10); d.tap(t); t.typeText("drawing thread"); d.tap(d.el("data.thread.new.start"))
            _ = rows.firstMatch.waitForExistence(timeout: 30) // a new thread takes a moment to reach the list
        }
        guard d.step("open a thread", act: { for _ in 0..<40 where !(rows.firstMatch.exists && rows.firstMatch.isHittable) { usleep(250_000) }; d.tap(rows.firstMatch) }, expect: { d.el("thread.composer").waitForExistence(timeout: 10) }) else { return }
        let paper = d.el("data.pad.paper")
        guard d.step("open the pad", act: { d.tap(d.el("data.draw")) }, expect: { paper.exists && paper.isHittable }) else { return }
        // the share of the paper that is not white, sampled every 2 px
        func ink() -> Int {
            guard let cg = paper.screenshot().image.cgImage, let data = cg.dataProvider?.data, let p = CFDataGetBytePtr(data) else { return -1 }
            let bpp = cg.bitsPerPixel / 8; var n = 0
            for y in stride(from: 4, to: cg.height - 4, by: 2) { for x in stride(from: 4, to: cg.width - 4, by: 2) {
                let i = y * cg.bytesPerRow + x * bpp; if p[i] < 235 || p[i + 1] < 235 || p[i + 2] < 235 { n += 1 } } }
            return n
        }
        func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate { paper.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y)) }
        let blank = ink()
        d.step("the pen draws", act: { at(0.1, 0.17).press(forDuration: 0.1, thenDragTo: at(0.42, 0.17)) }, expect: { ink() > blank + 20 })
        let stroked = ink()
        d.step("the Box tool", act: { d.tap(d.el("data.pad.box")) }, expect: { d.label("tap a side").exists })
        d.step("a box is dragged out", act: { at(0.52, 0.42).press(forDuration: 0.1, thenDragTo: at(0.83, 0.83)) }, expect: { ink() > stroked + 200 })
        d.shot("box")
        let boxed = ink()
        let alert = d.app.alerts["Length, e.g. 40 mm"]
        guard d.step("a tap on its right side asks its width", act: { at(0.833, 0.62).tap() }, expect: { alert.exists }) else { return }
        let field = alert.textFields.firstMatch
        d.step("40 mm narrows the box", act: {
            d.tap(field); field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 8) + "40 mm"); d.tap(alert.buttons["Set"])
        }, expect: { !alert.exists && ink() < boxed - 100 })
        d.shot("length")
        let narrowed = ink()
        // undo also drops the selection's dashes, so the paper is compared with the narrowed box, not with the picked one before it
        d.step("undo brings the width back", act: { d.tap(d.el("data.pad.undo")) }, expect: { ink() > narrowed + 100 })
        d.step("attach: the pad closes and the drawing waits in the composer", act: { d.tap(d.el("data.pad.attach")) }, expect: { !paper.exists && d.el("data.pending.images").exists })
        d.shot("attached")
        d.step("send it", act: { d.tap(d.el("thread.send")) }, expect: {
            // a picture with no words is the message's only child, and SwiftUI gives it the message's identifier
            (d.el("data.entry.image").exists || d.app.images["data.entry.user"].exists) && !d.el("data.pending.images").exists
        })
        d.shot("sent")
    }

    func test_bots_rooms() {
        d = Driver("bots-rooms"); defer { d.finish() }
        d.launch(); tab("Bots")
        d.step("bots list", act: {}, expect: { d.label("Bub").exists })
        d.step("open Bub", act: { d.tap(d.label("Bub")) }, expect: { d.el("thread.composer").exists || d.label("ready").exists })
        d.shot("bot"); back()
        d.step("rooms", act: { d.tap(d.app.buttons["Rooms"]) }, expect: { d.label("e2e-room").exists || d.label("No rooms yet").exists })
        if d.label("No rooms yet").exists { d.block("fixture: the hub has no room (rooms.create refused or not implemented)"); d.shot("no-rooms"); return }
        d.step("open the room", act: { d.tap(d.label("e2e-room")) }, expect: { d.app.textFields.firstMatch.exists })
        let post = d.app.textFields.firstMatch
        // typing fast (XCUITest's ~20 chars/s) into the room's field, then what it holds: dropped characters would be an app bug worth seeing
        d.tap(post); d.type(post, "hello room zqshort")
        let fast = (post.value as? String) ?? ""
        d.metrics["room_field_after_fast_typing"] = fast
        if fast != "hello room zqshort" { d.note("room field after fast typing held \"\(fast)\" instead of \"hello room zqshort\" (characters dropped)") }
        for _ in 0..<fast.count + 2 { post.typeText(XCUIKeyboardKey.delete.rawValue) }
        d.step("post to the room", act: {
            for ch in "hello room zqshort\n" { post.typeText(String(ch)); Thread.sleep(forTimeInterval: 0.12) }
        }, expect: { d.label("hello room").exists })
        d.shot("room")
    }

    // the thread's viewer panel: viewer.open opens it, viewer.source picks Board / Schematic / 3D / Files ...
    private func openViewer(_ kind: String) -> Bool {
        let id = "viewer.choice." + kind.lowercased()
        return d.step("open \(kind)", timeout: 25, act: {
            if d.el("viewer.close").exists {
                // already in the viewer: its kind strip (Board, Schematic, 3D, Mech, Files, Review)
                let tabBtn = d.app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", String(kind.prefix(3)))).firstMatch
                d.tap(tabBtn)
            } else {
                d.tap(d.el("viewer.open")); d.tap(d.el(id))   // viewer.open lists the kinds as viewer.choice.*
            }
        }, expect: { d.el("viewer.close").exists })
    }

    func test_viewers() {
        d = Driver("viewers"); defer { d.finish() }
        d.launch(); tab("Threads")
        guard openThread(0) else { return }
        for kind in ["Board", "Schematic", "3D"] {
            guard openViewer(kind) else { break }
            Thread.sleep(forTimeInterval: 3)
            if d.label("in this project yet").exists { d.block("fixture: no \(kind.lowercased()) in the project (the hub's project has no KiCad project/STEP the viewer lists)") }
            if d.label("Loading 3D").exists { d.note("3D model still loading after 3 s (STEP conversion)") }
            d.app.swipeLeft(); d.app.pinch(withScale: 1.5, velocity: 1)
            d.shot("viewer-\(kind)")
            if d.el("viewer.close").exists { d.el("viewer.close").tap() }
        }
    }

    /// The Files quick-edit (DataViewer.swift DataQuickEdit; Android: scripts/mobile/android-files-edit.sh) against scripts/mobile/ios-files-edit.sh's
    /// hub: the thread's Files tab, README.md read, Edit, typed text says Unsaved, Save writes it through the hub (the script checks the disk), Share
    /// opens the share sheet with the file.
    func test_files_edit() {
        d = Driver("files-edit"); defer { d.finish() }
        d.app.terminate()
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "viewer:t1", "BACKPLANE_PERFORMANCE": "1"]
        d.app.launch(); d.skipTour()
        let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard"); if sb.buttons["Allow"].waitForExistence(timeout: 4) { sb.buttons["Allow"].tap() }
        guard d.step("the Files tab lists the project", timeout: 40, act: {}, expect: { d.el("data.file.README.md").exists }) else { return }
        d.shot("01-files")
        guard d.step("README.md opens, read", timeout: 20, act: { d.tap(d.el("data.file.README.md")) }, expect: { d.el("data.preview.share").exists && d.label("Motor driver board").exists }) else { return }
        Thread.sleep(forTimeInterval: 1); d.shot("02-read")
        guard d.step("Edit turns it into a text editor", act: { d.tap(d.app.buttons["Edit"].firstMatch) }, expect: { d.el("data.edit.field").exists }) else { return }
        let field = d.el("data.edit.field")
        d.step("typed text says Unsaved", act: { d.tap(field); d.type(field, "Rev B ") }, expect: { d.el("data.edit.dirty").exists })
        d.shot("03-edit-dirty")
        d.step("Save writes it", timeout: 20, act: { d.tap(d.el("data.edit.save")) }, expect: { d.label("Saved").exists && !d.el("data.edit.dirty").exists })
        d.tap(d.app.buttons["Read"].firstMatch); Thread.sleep(forTimeInterval: 1)
        d.shot("04-saved")
        d.step("Share opens the share sheet with the file", timeout: 20, act: { d.tap(d.el("data.preview.share")) }, expect: { d.app.otherElements["ActivityListView"].exists || d.label("README").exists && d.app.buttons["Copy"].exists || d.app.collectionViews.count > 0 && d.label("Copy").exists })
        Thread.sleep(forTimeInterval: 1.5); d.shot("05-share-sheet")
    }

    /// The System tab (DataViewer.swift DataSystemTab) against scripts/mobile/ios-system-journey.sh's hub: a project's two-board system is listed, a
    /// press opens a board on the Board tab, and "Open the 3D assembly" opens both boards on the Mech tab.
    func test_system() {
        d = Driver("system"); defer { d.finish() }
        d.app.terminate()
        // No BACKPLANE_VTAB: it picks its tab again whenever the files are read, which a press here causes.
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "viewer:t1", "BACKPLANE_PERFORMANCE": "1"]
        d.app.launch(); d.skipTour()
        let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard"); if sb.buttons["Allow"].waitForExistence(timeout: 4) { sb.buttons["Allow"].tap() }
        let page = d.el("data.vtab.System"), list = d.el("data.system.list"), assembly = d.el("data.system.0.assembly")
        // What was opened must stay: a page that falls back to the list is a failure.
        func stays(_ what: String, _ shot: String, _ there: () -> Bool) {
            Thread.sleep(forTimeInterval: 10)
            d.step(what, timeout: 90, act: {}, expect: { !list.exists && there() })
            d.shot(shot)
        }
        guard d.step("the viewer has a System tab", timeout: 60, act: {}, expect: { page.exists }),
              d.step("it lists the system and its assembly", timeout: 60, act: { d.tap(page) }, expect: { d.label("Two-Board Mezzanine Sample").exists && assembly.exists }) else { d.shot("00-stuck"); return }
        let boards = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.system.0.board.'"))
        d.step("both boards are listed and can be opened", act: {}, expect: { boards.count == 2 && boards.element(boundBy: 0).isEnabled && boards.element(boundBy: 1).isEnabled })
        d.shot("01-system")
        d.step("a board leaves the list", timeout: 30, act: { d.tap(boards.element(boundBy: 1)) }, expect: { !list.exists })
        stays("the board is drawn and stays", "02-board") { self.d.el("data.viewer.surface").exists }
        guard d.step("the System tab is back", timeout: 60, act: { d.tap(page) }, expect: { assembly.exists }) else { d.shot("02-stuck"); return }
        d.step("the assembly leaves the list", timeout: 30, act: { d.tap(assembly) }, expect: { !list.exists })
        stays("the 3D assembly is drawn and stays", "03-assembly") { (self.d.el("data.mech.surface").value as? String ?? "").contains("system.kicad_mbasm") }
    }

    /// Box select and an agent at work (AgentLive.swift, BoxSelect.swift) against scripts/mobile/ios-duo-journey.sh's hub. A phone has the prompt bar over the
    /// viewer and the banner over the thread; a wide screen has the viewer beside the thread, and the chip in its composer.
    private func duo(_ page: String, _ more: [String: String] = [:]) {
        d.app.terminate()
        let wide = d.env["DUO_WIDE"] == "1"
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": wide || page.isEmpty ? "t1" : "viewer:t1", "BACKPLANE_VTAB": page, "BACKPLANE_PERFORMANCE": "1"]
            .merging(wide ? ["BACKPLANE_DUO": "pane,nosidebar"] : [:]) { a, _ in a }.merging(more) { _, b in b }
        d.app.launch(); d.skipTour()
        let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard"); if sb.buttons["Allow"].waitForExistence(timeout: 2) { sb.buttons["Allow"].tap() }
    }
    private func drag(_ e: XCUIElement, _ a: CGVector, _ b: CGVector) {
        e.coordinate(withNormalizedOffset: a).press(forDuration: 0.05, thenDragTo: e.coordinate(withNormalizedOffset: b), withVelocity: .slow, thenHoldForDuration: 0.1)
    }
    /// Run on the wide simulator. Measure the grip's displacement so the test also checks the actual layout after each gesture.
    func test_duo_split() {
        d = Driver("duo-split"); defer { d.finish() }
        duo("Files", ["BACKPLANE_DUO_FRAME": "626x890", "BACKPLANE_DUO": "pane,nosidebar", "BACKPLANE_SELECT": "t1"])
        let grip = d.el("duo.split")
        guard d.step("the upright divider is reachable", timeout: 60, act: {}, expect: { grip.isHittable }) else { return }
        let middle = grip.frame.midY
        func move(_ dy: CGFloat) {
            let start = grip.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            start.press(forDuration: 0.1, thenDragTo: start.withOffset(CGVector(dx: 0, dy: dy)), withVelocity: .slow, thenHoldForDuration: 0.1)
        }
        guard d.step("drag up to a 312 point viewer", act: { move(-134) },
                     expect: { grip.exists && abs(grip.frame.midY - middle + 133) < 2 }) else { return }
        d.shot("low")
        guard d.step("drag down to leave 300 points for the thread", act: { move(278) },
                     expect: { grip.exists && abs(grip.frame.midY - middle - 145) < 2 }) else { return }
        d.shot("high")
        d.step("double tap restores the crease", act: { grip.doubleTap() },
               expect: { grip.exists && abs(grip.frame.midY - middle) < 2 })
        d.shot("reset")
    }

    /// The composer's model held: one touch brings the favorites up, slides onto one and lets go (FavoriteModelsMenu.swift), in both of the iPhone Duo's
    /// sizes, without and with the keyboard. data-hub.sh's hub with FAVORITES=1 (opencode is not installed there).
    /// FAVORITES=1 JOURNEYS=favorites scripts/mobile/ios-duo-journey.sh duo wide (the Duo simulator is a folded one; wide stands in for the open one).
    func test_favorites() {
        d = Driver("favorites"); defer { d.finish() }
        let chip = d.el("data.thread.model"), menu = d.el("data.favorites")
        func row(_ key: String) -> XCUIElement { d.el("data.fav." + key) }
        func middle(_ e: XCUIElement) -> XCUICoordinate { e.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)) }
        func slide(to p: XCUICoordinate) { middle(chip).press(forDuration: 0.7, thenDragTo: p, withVelocity: .slow, thenHoldForDuration: 1.5) }
        func at(_ p: CGPoint) -> XCUICoordinate { d.app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: p.x, dy: p.y)) }
        for frame in [d.env["DUO_WIDE"] == "1" ? "626x890" : "own"] {
            duo("", frame == "own" ? ["BACKPLANE_DUO": "", "BACKPLANE_SELECT": "t1"] : ["BACKPLANE_DUO_FRAME": frame, "BACKPLANE_DUO": "", "BACKPLANE_SELECT": "t1"])
            guard d.step("\(frame): the thread is open", timeout: 60, act: {}, expect: { chip.exists && chip.isHittable }) else { return }
            for keys in [false, true] {
                let name = frame + (keys ? "-keyboard" : "")
                if keys { d.step("\(name): the keyboard is up", act: { d.tap(d.el("thread.composer")) }, expect: { d.app.keyboards.firstMatch.exists }); Thread.sleep(forTimeInterval: 1) }
                guard chip.exists else { d.note("\(name): no chip while typing (the model is in the + menu)"); continue }
                // held and let go where it is: it stays, clear of the chip and whole on the screen; its rows say where to slide
                guard d.step("\(name): held, it stays open", act: { middle(chip).press(forDuration: 0.8) }, expect: { menu.exists && row("claude/sonnet").exists }) else { return }
                Thread.sleep(forTimeInterval: 0.4)
                d.shot(name + "-open")
                let opus = row("claude/opus").frame, sonnet = row("claude/sonnet").frame, off = row("opencode/glm-5").frame, c = chip.frame
                d.step("\(name): beside the chip, 44 pt rows, the unavailable one off", act: {}, expect: {
                    opus.height >= 44 && !opus.intersects(c) && (sonnet.maxY <= opus.minY + 1) && off.minY > 0 && !row("opencode/glm-5").isEnabled && row("claude/sonnet").isEnabled })
                d.step("\(name): a touch beside it puts it away", act: { at(CGPoint(x: sonnet.maxX + 40, y: off.minY - 30)).tap() }, expect: { !menu.exists })
                d.step("\(name): the keyboard is as it was", act: {}, expect: { d.app.keyboards.firstMatch.exists == keys })
                // one touch each from here
                func on(_ key: String) -> Bool { middle(chip).press(forDuration: 0.8); let yes = row(key).waitForExistence(timeout: 3) && row(key).isSelected; at(CGPoint(x: sonnet.maxX + 40, y: off.minY - 30)).tap(); return yes }
                d.step("\(name): slide onto sonnet and let go", act: { slide(to: at(CGPoint(x: sonnet.midX, y: sonnet.midY))) }, expect: { !menu.exists })
                d.step("\(name): the thread is on sonnet", timeout: 20, act: {}, expect: { on("claude/sonnet") })
                d.step("\(name): let go outside", act: { slide(to: at(CGPoint(x: sonnet.maxX + 40, y: off.minY - 30))) }, expect: { !menu.exists })
                d.step("\(name): let go on the unavailable one", act: { slide(to: at(CGPoint(x: off.midX, y: off.midY))) }, expect: { !menu.exists })
                d.step("\(name): still on sonnet", timeout: 20, act: {}, expect: { on("claude/sonnet") })
                d.step("\(name): left open, a tap picks opus", act: { middle(chip).press(forDuration: 0.8); d.tap(row("claude/opus")) }, expect: { !menu.exists })
                d.step("\(name): the thread is on opus", timeout: 20, act: {}, expect: { on("claude/opus") })
                d.step("\(name): the keyboard is still as it was", act: {}, expect: { d.app.keyboards.firstMatch.exists == keys })
            }
            let star = d.el("data.pick.model.claude/haiku")
            d.step("\(frame): a quick drag from it is no press of it", act: { middle(chip).press(forDuration: 0.02, thenDragTo: middle(chip).withOffset(CGVector(dx: 0, dy: -160)), withVelocity: .fast, thenHoldForDuration: 0.6) },
                   expect: { !menu.exists && !star.exists })
            d.step("\(frame): a tap opens the full picker", act: { d.tap(chip) }, expect: { !menu.exists && star.exists })
            d.shot(frame + "-picker")
        }
    }

    /// The full picker (ModelDeckSheet.swift) on t1, a hub seeded with FAVORITES=1: looking at another agent, choosing and starring change nothing on the
    /// thread; Cancel drops the draft; Set takes agent, model and effort together. Shots a (browsing), b (chosen, not set) and c (starred).
    func test_model_deck() {
        d = Driver("model-deck"); defer { d.finish() }
        let chip = d.el("data.thread.model"), set = d.el("data.picker.set"), now = d.el("data.picker.now"), next = d.el("data.picker.next")
        let wide = d.env["DUO_WIDE"] == "1", name = wide ? "unfolded" : "own"
        duo("", (wide ? ["BACKPLANE_DUO_FRAME": "626x890"] : [:]).merging(["BACKPLANE_DUO": "", "BACKPLANE_SELECT": "t1"]) { a, _ in a })
        guard d.step("the thread is open", timeout: 60, act: {}, expect: { chip.exists && chip.isHittable }) else { return }
        func open(_ on: String) -> Bool { d.step("the picker says \(on)", timeout: 20, act: { d.tap(chip) }, expect: { now.exists && now.label.contains(on) && !next.exists && !set.isEnabled }) }
        guard open("Claude") else { return }
        let before = now.label
        if d.app.frame.width >= 600 {
            // an unfolded phone: it stands at the model, clear of it, and with the keyboard up too
            func clear() -> Bool { set.frame.maxY <= chip.frame.minY + 1 && d.app.frame.contains(set.frame) && d.app.frame.contains(d.el("data.picker.cancel").frame) }
            // in the system's own area around it: on a Duo open on its side a spot of the app's frame goes out as if it stood upright, past the screen
            func beside() -> XCUICoordinate { d.app.descendants(matching: .any)["PopoverDismissRegion"].firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.82, dy: wide ? 0.2 : 0.5)) }
            d.step("it stands over the model it belongs to", act: {}, expect: { clear() })
            d.step("a tap beside it puts it away", act: { beside().tap() }, expect: { !set.exists })
            let box = d.app.textViews.firstMatch.exists ? d.app.textViews.firstMatch : d.app.textFields.firstMatch
            d.tap(box); _ = d.app.keyboards.firstMatch.waitForExistence(timeout: 4)
            guard open("Claude") else { return }
            d.note("keyboard \(d.app.keyboards.firstMatch.exists), model \(chip.frame), Set \(set.frame), window \(d.app.frame)")
            d.step("and with the keyboard up before", act: {}, expect: { clear() })
        }
        Thread.sleep(forTimeInterval: 1); d.shot(name + "-0-open")
        d.step("another agent's models, nothing chosen", act: { d.tap(d.el("data.deck.codex")) }, expect: { d.el("data.pick.model.codex/").isHittable && now.label == before && !set.isEnabled })
        Thread.sleep(forTimeInterval: 0.6); d.shot(name + "-a-browsing")
        let sol = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.pick.model.codex/gpt'")).firstMatch
        let model = String(sol.identifier.dropFirst("data.pick.model.".count)), star = d.el("data.star." + model)
        d.step("a star is kept and nothing else moves", act: { d.tap(star) }, expect: { star.label.contains("Remove") && now.label == before && !next.exists && !set.isEnabled })
        Thread.sleep(forTimeInterval: 0.6); d.shot(name + "-c-starred")
        d.step("a tile is a draft", act: { d.tap(sol) }, expect: { next.exists && next.label.contains("Codex") && now.label == before && set.isEnabled })
        let ramp = d.el("data.pick.effort")
        d.step("a finger along the ramp", act: { ramp.coordinate(withNormalizedOffset: CGVector(dx: 0.1, dy: 0.8)).press(forDuration: 0.05, thenDragTo: ramp.coordinate(withNormalizedOffset: CGVector(dx: 0.97, dy: 0.8)), withVelocity: .slow, thenHoldForDuration: 0.1) },
               expect: { (ramp.value as? String).map { !$0.hasPrefix("Auto") } ?? false })
        Thread.sleep(forTimeInterval: 0.6); d.shot(name + "-b-chosen")
        d.step("Cancel drops it", act: { d.tap(d.el("data.picker.cancel")) }, expect: { !set.exists })
        guard open("Claude") else { return }
        d.step("the star stayed, on the favorites' page", act: { d.tap(d.el("data.deck.*")) }, expect: { d.el("data.pick.model." + model).isHittable })
        Thread.sleep(forTimeInterval: 0.6); d.shot(name + "-d-favorites")
        let wheel = d.el("data.deck.*").frame, here = d.app.coordinate(withNormalizedOffset: .zero)
        for _ in 0..<5 where !d.app.frame.insetBy(dx: 40, dy: 0).contains(d.el("data.deck.opencode").frame) {
            here.withOffset(CGVector(dx: wheel.midX + 90, dy: wheel.midY)).press(forDuration: 0.05, thenDragTo: here.withOffset(CGVector(dx: wheel.midX - 90, dy: wheel.midY)))
            Thread.sleep(forTimeInterval: 1)
        }
        d.step("an agent that is not here says so", act: { d.tap(d.el("data.deck.opencode")) }, expect: { d.el("data.deck.missing").exists && !set.isEnabled })
        Thread.sleep(forTimeInterval: 0.6); d.shot(name + "-e-missing")
        d.step("search finds another agent's model", act: { d.tap(d.el("data.picker.find")); d.type(d.el("data.picker.search"), "gpt") }, expect: { d.el("data.pick.model." + model).exists })
        d.shot(name + "-f-search")
        d.step("chosen from the search", act: { d.tap(d.el("data.pick.model." + model)) }, expect: { next.exists && set.isEnabled })
        d.step("Set closes it", timeout: 20, act: { d.tap(set) }, expect: { !set.exists })
        guard open("Codex") else { return }
        d.shot(name + "-g-set")
    }

    /// The bar an iPhone Duo stands at the side: a thread's buttons are in it and work, folded and open on its side; open, the viewer beside the thread has
    /// its Close there, and its tabs take presses (the system's empty bar over them swallows what is moved up under it).
    func test_duo_bar() throws {
        d = Driver("duo-bar"); defer { d.finish() }
        func open(_ more: [String: String] = [:]) {
            d.app.terminate()
            d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "t1", "BACKPLANE_ACTS": "ob-skip"].merging(more) { $1 }
            d.app.launch()
        }
        open()
        guard d.step("the thread", timeout: 40, act: {}, expect: { d.el("data.thread.design").exists }) else { return }
        let page = d.app.windows.firstMatch.frame.size, viewer = d.el("data.thread.design")
        try XCTSkipIf(viewer.frame.width > 0 && viewer.frame.minY < 120, "the bars lie on top on this phone")
        let wide = page.width >= 580
        let ids = ["data.thread.design", "data.thread.find"] + (wide ? [] : ["data.thread.bar.new"]) + ["data.chat.term"]
        d.step("its buttons stand one under the other, in their order", act: {}, expect: {
            let f = ids.map { d.el($0) }
            return f.allSatisfy(\.exists) && zip(f, f.dropFirst()).allSatisfy { $0.frame.maxY <= $1.frame.minY + 1 && abs($0.frame.midX - $1.frame.midX) < 6 }
        })
        if wide { d.step("New is in the list beside it, not in the bar", act: {}, expect: { !d.el("data.thread.bar.new").exists }) }
        d.shot("bar")
        d.step("Find opens the find bar", act: { d.tap(d.el("data.thread.find")) }, expect: { d.el("data.find.bar").exists })
        d.step("with the keyboard up the viewer's button stays", act: { d.tap(d.el("data.find.bar")) }, expect: { d.app.keyboards.firstMatch.exists && d.el("data.thread.design").isHittable })
        d.shot("find")
        if !wide {
            open()
            d.step("New thread opens its sheet", timeout: 40, act: { d.tap(d.el("data.thread.bar.new")) }, expect: { d.app.buttons["Start"].exists })
            d.shot("new")
            return
        }
        open(["BACKPLANE_DUO": "pane"])
        let close = d.el("duo.pane.close"), tab = d.el("data.vtab.Diff")
        guard d.step("the viewer beside it has its Close in the bar", timeout: 40, act: {}, expect: { close.exists && close.isHittable && tab.exists }) else { return }
        d.step("a tab takes a press near its upper edge", act: { tab.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)).tap() }, expect: { tab.isSelected })
        d.shot("pane")
        d.step("Close puts the viewer away", act: { close.tap() }, expect: { !tab.exists })
    }

    func test_duo_box() {
        d = Driver("duo-box"); defer { d.finish() }
        let wide = d.env["DUO_WIDE"] == "1"
        for page in ["Board", "Schematic"] {
            duo(page)
            guard d.step("\(page) offers the box", timeout: 60, act: {}, expect: { d.el("viewer.mode.select").exists }) else { return }
            Thread.sleep(forTimeInterval: 2)
            d.tap(d.el("viewer.mode.select"))
            d.step("a drag on the \(page) puts a chip in the composer", timeout: 25, act: { drag(d.el("data.viewer.surface"), CGVector(dx: 0.25, dy: 0.35), CGVector(dx: 0.75, dy: 0.62)) },
                   expect: { d.el("composer.selection").exists })
            d.shot(page + "-boxed")
            if !wide { d.step("the prompt bar is there without a composer", act: {}, expect: { d.el("viewer.box.prompt").exists }) }
            if page == "Board", !wide {
                d.type(d.el("viewer.box.prompt"), "Move these left")
                d.shot("prompt")
                d.step("Send takes the selection away", act: { d.tap(d.el("viewer.box.send")) }, expect: { !d.el("composer.selection").exists })
            } else {
                d.step("x takes the selection and its box away", act: { d.tap(d.el("composer.selection.drop")) }, expect: { !d.el("composer.selection").exists })
                Thread.sleep(forTimeInterval: 1); d.shot(page + "-dropped")
            }
        }
        duo("Mech")
        guard d.step("the model offers the box", timeout: 90, act: {}, expect: { d.el("viewer.mode.select").exists }) else { return }
        Thread.sleep(forTimeInterval: 2)
        d.tap(d.el("viewer.mode.select"))
        d.step("a drag on the model puts a chip in the composer", timeout: 25, act: { drag(d.el("data.mech.surface"), CGVector(dx: 0.25, dy: 0.35), CGVector(dx: 0.75, dy: 0.65)) },
               expect: { d.el("composer.selection").exists })
        d.shot("Mech-boxed")
    }
    /// A mark's whole life under a thumb: placed by a tap, moved, resized, typed and typed again, deleted and back; two fingers zoom with a tool in hand; sent.
    func test_viewer_marks() {
        d = Driver("viewer-marks"); defer { d.finish() }
        let wide = d.env["DUO_WIDE"] == "1"
        func at(_ e: XCUIElement, _ x: CGFloat, _ y: CGFloat) -> XCUICoordinate { e.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y)) }
        func pull(_ from: CGPoint, _ dx: CGFloat, _ dy: CGFloat) {
            let o = d.app.coordinate(withNormalizedOffset: .zero)
            let a = o.withOffset(CGVector(dx: from.x, dy: from.y))
            a.press(forDuration: 0.05, thenDragTo: a.withOffset(CGVector(dx: dx, dy: dy)), withVelocity: .slow, thenHoldForDuration: 0.1)
        }
        func near(_ a: CGFloat, _ b: CGFloat, _ by: CGFloat = 8) -> Bool { abs(a - b) <= by }
        for page in ["Board", "Schematic"] {
            duo(page)
            let face = d.el("data.viewer.surface"), mark = d.el("design.mark.0")
            guard d.step("\(page) has its modes", timeout: 60, act: {}, expect: { ["move", "select", "text", "box", "arrow"].allSatisfy { d.el("viewer.mode." + $0).exists } }) else { return }
            Thread.sleep(forTimeInterval: 2)
            d.tap(d.el("viewer.mode.box"))
            guard d.step("a tap places a box", act: { at(face, 0.45, 0.4).tap() }, expect: { mark.exists }) else { return }
            var was = mark.frame
            d.step("a corner resizes it", act: { pull(CGPoint(x: was.maxX, y: was.maxY), 40, 30) }, expect: { near(mark.frame.width, was.width + 40) && near(mark.frame.height, was.height + 30) && near(mark.frame.minX, was.minX) })
            was = mark.frame
            d.step("a drag in it moves it", act: { pull(CGPoint(x: was.midX, y: was.midY), -30, 25) }, expect: { near(mark.frame.minX, was.minX - 30) && near(mark.frame.minY, was.minY + 25) && near(mark.frame.width, was.width) })
            was = mark.frame
            d.step("two fingers zoom with Box in hand", act: { face.pinch(withScale: 1.6, velocity: 1) }, expect: { mark.frame.width > was.width * 1.25 && !d.el("design.mark.1").exists })
            d.shot(page + "-box")
            d.step("Delete takes it away", act: { if !d.el("design.mark.delete").exists { mark.tap() }; d.tap(d.el("design.mark.delete")) }, expect: { !mark.exists })
            d.step("Undo brings it back", act: { d.tap(d.el("design.undo")) }, expect: { mark.exists })
            was = mark.frame
            d.tap(d.el("viewer.mode.text"))
            d.step("a tap opens a text box", act: { at(face, wide ? 0.1 : 0.3, 0.72).tap() }, expect: { d.el("design.mark.words").exists })
            let still = was
            d.type(d.el("design.mark.words"), "Move this")
            d.shot(page + "-typing")
            d.step("Done leaves the words on the \(page)", act: { d.tap(d.el("design.mark.done")) }, expect: { d.el("design.mark.1").label.hasSuffix("Move this") })
            d.step("and the view is back where it was", act: {}, expect: { near(mark.frame.minY, still.minY, 3) && near(mark.frame.width, still.width, 3) })
            d.step("Edit text types on", act: { d.tap(d.el("design.mark.edit")); d.type(d.el("design.mark.words"), " left"); d.tap(d.el("design.mark.done")) }, expect: { d.el("design.mark.1").label.hasSuffix("Move this left") })
            d.tap(d.el("viewer.mode.arrow"))
            d.step("a drag draws an arrow", act: { at(face, 0.75, 0.3).press(forDuration: 0.05, thenDragTo: at(face, 0.6, 0.45)) }, expect: { d.el("design.mark.2").exists })
            d.shot(page + "-marks")
            d.tap(d.el("viewer.mode.move"))
            was = mark.frame
            d.step("in Move one finger moves the \(page) and its marks", act: { at(face, 0.08, 0.9).press(forDuration: 0.05, thenDragTo: at(face, 0.3, 0.9)) }, expect: { mark.frame.minX > was.minX + 30 })
            d.step("pulled to the right again and again, the \(page) stays", act: {
                for x in [0.08, 0.3, 0.5, 0.08, 0.3, 0.5] { at(face, x, 0.9).press(forDuration: 0, thenDragTo: at(face, x + 0.25, 0.9), withVelocity: .fast, thenHoldForDuration: 0) }
            }, expect: { mark.exists && d.el("viewer.mode.move").exists })
            d.step("Send takes them to the thread", timeout: 25, act: { d.tap(d.el("design.review")); d.tap(d.el("design.send")) }, expect: { !mark.exists && !d.el("design.send").exists })
        }
        duo("Mech")
        guard d.step("the model has the modes", timeout: 90, act: {}, expect: { d.el("viewer.mode.arrow").exists }) else { return }
        Thread.sleep(forTimeInterval: 3)
        let face = d.el("data.mech.surface"), mark = d.el("design.mark.0")
        d.tap(d.el("viewer.mode.arrow"))
        d.step("a tap points an arrow at the model", act: { at(face, 0.5, 0.45).tap() }, expect: { mark.exists })
        d.shot("Mech-arrow")
        d.tap(d.el("viewer.mode.move"))
        let was = mark.frame
        d.step("the arrow stays on its spot while the model turns", act: { at(face, 0.3, 0.3).press(forDuration: 0.05, thenDragTo: at(face, 0.6, 0.35)) }, expect: { mark.exists && (!near(mark.frame.minX, was.minX, 2) || !near(mark.frame.minY, was.minY, 2)) })
        d.shot("Mech-turned")
        if !wide { d.step("Back leaves the viewer", act: { d.back() }, expect: { !d.el("viewer.mode.arrow").exists }) }
    }
    /// The phone on its side: every mode in reach, the words above the keyboard, and the view back where it was after them.
    func test_viewer_side() {
        d = Driver("viewer-side"); defer { XCUIDevice.shared.orientation = .portrait; d.finish() }
        XCUIDevice.shared.orientation = .landscapeLeft
        duo("Board", ["BACKPLANE_VIEWER_SIDE": "1"])
        guard d.step("the modes are there", timeout: 60, act: {}, expect: { d.el("viewer.mode.text").exists }) else { return }
        Thread.sleep(forTimeInterval: 2)
        d.note("window \(d.app.frame.size)")
        d.step("the phone lies on its side", act: {}, expect: { d.app.frame.width > d.app.frame.height })
        let face = d.el("data.viewer.surface"), words = d.el("design.mark.words"), done = d.el("design.mark.done"), mark = d.el("design.mark.0")
        d.shot("side")
        d.step("on its side every mode can be tapped", act: {}, expect: { ["move", "select", "text", "box", "arrow"].allSatisfy { d.el("viewer.mode." + $0).isHittable } })
        d.tap(d.el("viewer.mode.box"))
        d.step("a tap places a box", act: { face.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.45)).tap() }, expect: { mark.exists })
        d.shot("box")
        let was = mark.frame
        d.tap(d.el("viewer.mode.text"))
        d.step("a tap opens a text box", act: { face.coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.85)).tap() }, expect: { words.exists })
        guard words.exists else { return }
        d.type(words, "Move this"); d.shot("typing")
        d.step("its words stand above the keyboard", act: {}, expect: { words.isHittable && done.isHittable && words.frame.maxY <= d.app.keyboards.firstMatch.frame.minY + 1 })
        d.step("Done puts the view back", act: { d.tap(done) }, expect: { !words.exists && abs(mark.frame.minY - was.minY) < 3 })
        d.shot("done")
    }
    /// Fast typing in a mark's field loses nothing.
    func test_marks_typing() {
        d = Driver("marks-typing"); defer { d.finish() }
        duo("Board")
        let face = d.el("data.viewer.surface"), words = d.el("design.mark.words"), all = "one two three four five six seven eight nine ten"
        guard d.step("the modes are there", timeout: 60, act: {}, expect: { d.el("viewer.mode.text").exists }) else { return }
        Thread.sleep(forTimeInterval: 2)
        d.tap(d.el("viewer.mode.text"))
        for n in 1...5 {
            d.step("text box \(n) opens", act: { face.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.72)).tap() }, expect: { words.exists })
            guard words.exists else { return }
            d.type(words, all); d.note("field: \(words.value as? String ?? "")")
            d.step("text box \(n) has all its words", act: { d.tap(d.el("design.mark.done")) }, expect: { d.el("design.mark.0").label.hasSuffix(all) })
            d.tap(d.el("design.mark.delete"))
        }
    }
    func test_duo_solidcraft() {
        d = Driver("duo-solidcraft"); defer { d.finish() }
        duo("Mech")
        guard d.step("SolidCraft Web opens", timeout: 60, act: { let step = d.app.buttons["bracket.step"].firstMatch; if step.waitForExistence(timeout: 50) { step.tap() }; d.tap(d.el("data.mech.solidcraft")) }, expect: { d.el("data.solidcraft.close").exists }) else { return }
        guard d.step("it is ready and offers the box", timeout: 150, act: {}, expect: { d.el("data.solidcraft.box").exists }) else { return }
        Thread.sleep(forTimeInterval: 4); d.shot("ready")
        d.tap(d.el("data.solidcraft.box"))
        let web = d.app.webViews.firstMatch
        d.step("a drag over the page selects in SolidCraft", timeout: 30, act: { drag(web, CGVector(dx: 0.3, dy: 0.3), CGVector(dx: 0.75, dy: 0.7)) }, expect: { d.el("composer.selection").exists })
        d.shot("boxed")
        d.step("x", act: { d.tap(d.el("composer.selection.drop")) }, expect: { !d.el("composer.selection").exists })
        d.step("Attach selection takes what is selected", timeout: 20, act: { d.tap(d.el("data.solidcraft.attach")) }, expect: { d.el("composer.selection").exists })
        d.shot("attached")
    }
    func test_duo_live() {
        d = Driver("duo-live"); defer { d.finish() }
        let wide = d.env["DUO_WIDE"] == "1"
        func acts(_ kind: String, _ path: String, _ steps: [(String, String, [String], [String], [Double])]) -> String {
            let all = steps.map { s in ["kind": kind, "path": path, "phase": s.0, "summary": s.1, "target_refs": s.2, "target_nets": s.3, "focus_bbox_mm": s.4, "ttl_ms": 6000] as [String: Any] }
            return String(data: try! JSONSerialization.data(withJSONObject: all), encoding: .utf8)!
        }
        let board = acts("board", "ecc83.kicad_pcb", [("move", "Moving U1 (149.23, 113.66 mm)", ["U1"], [], [149.225, 113.665, 149.225, 113.665]), ("route", "Routing GND", [], ["GND"], []), ("edit", "Editing R1", ["R1", "C1"], [], [])])
        duo("Board", ["BACKPLANE_LIVE": board])
        guard d.step("the pill says what the agent does", timeout: 60, act: {}, expect: { d.el("viewer.live.pill").exists }) else { return }
        for i in 0..<3 { Thread.sleep(forTimeInterval: 3); d.shot("board-\(i)") }
        d.step("a finger on the board pauses following", act: { drag(d.el("data.viewer.surface"), CGVector(dx: 0.6, dy: 0.7), CGVector(dx: 0.3, dy: 0.5)) }, expect: { d.el("viewer.live.recenter").exists })
        d.shot("paused")
        d.step("Re-center follows again", act: { d.tap(d.el("viewer.live.recenter")) }, expect: { d.el("viewer.live.follow").exists && !d.el("viewer.live.recenter").exists })
        Thread.sleep(forTimeInterval: 1); d.shot("recentered")
        duo("Mech", ["BACKPLANE_LIVE": acts("mech", d.env["DUO_MODEL"].flatMap { $0.isEmpty ? nil : $0 } ?? "mech/bracket.step", [("edit", "Filleting F12", [], [], [])])])
        _ = d.el("viewer.mode.select").waitForExistence(timeout: 90)
        d.step("the model says it too", timeout: 60, act: {}, expect: { d.el("viewer.live.pill").exists && d.el("viewer.live.follow").exists })
        Thread.sleep(forTimeInterval: 1); d.shot("mech")
        duo("Schematic", ["BACKPLANE_LIVE": board])
        d.step("a step on another page opens it", timeout: 60, act: { _ = d.el("viewer.live.pill").waitForExistence(timeout: 50); d.tap(d.el("viewer.live.pill")) }, expect: { d.el("viewer.live.follow").exists })
        d.shot("jumped")
        if !wide {
            duo("", ["BACKPLANE_LIVE": board])
            guard d.step("the thread shows the banner", timeout: 60, act: {}, expect: { d.el("thread.live").exists }) else { return }
            d.shot("banner")
            d.step("one press opens the viewer at work", timeout: 40, act: { d.tap(d.el("thread.live")) }, expect: { d.el("viewer.live.follow").exists })
            Thread.sleep(forTimeInterval: 2); d.shot("banner-opened")
        }
    }

    /// The BOM and Checks panels under the schematic (DataMgmt.swift; Android: scripts/mobile/android-mgmt.sh) against scripts/mobile/ios-mgmt-journey.sh's
    /// hub: the tabs of the strip, the BOM's rows with stock in words, a line's MPN written into the saved schematic and put back, the findings by rule.
    func test_mgmt() {
        d = Driver("mgmt"); defer { d.finish() }
        // data-hub.sh's thread "Fix the ecc83 board" (t1), opened as the app starts
        d.app.terminate()
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "t1", "BACKPLANE_PERFORMANCE": "1"]
        d.app.launch(); d.skipTour()
        let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard"); if sb.buttons["Allow"].waitForExistence(timeout: 4) { sb.buttons["Allow"].tap() }
        guard d.step("the thread is open", timeout: 30, act: {}, expect: { d.el("thread.composer").exists }) else { return }
        guard d.step("the Viewer, from the thread's actions", timeout: 20, act: { d.tap(d.el("data.thread.more")); d.tap(d.el("data.thread.viewer")) }, expect: { d.el("data.vtab.Schematic").exists }) else { d.shot("no-viewer"); return }
        guard d.step("its Schematic tab", timeout: 30, act: { d.tap(d.el("data.vtab.Schematic")) }, expect: { d.el("data.viewer.surface").exists }) else { d.shot("no-schematic"); return }
        guard d.step("the strip under the schematic has BOM and Checks", timeout: 40, act: {}, expect: { d.el("mgmt.tab.bom").exists && d.el("mgmt.tab.checks").exists }) else { d.shot("no-strip"); return }
        d.shot("strip")
        guard d.step("BOM: its lines", timeout: 40, act: { d.tap(d.el("mgmt.tab.bom")) }, expect: { d.label("parts in").exists && d.el("mgmt.bom.filter").exists }) else { d.shot("no-bom"); return }
        d.step("stock in words: low and out", timeout: 40, act: {}, expect: { d.label("low 3").exists && d.label("out 0").exists })
        d.shot("bom")
        let filter = d.el("mgmt.bom.filter")
        d.step("the filter finds R3", act: { d.tap(filter); d.type(filter, "R3") }, expect: { d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'mgmt.bom.row.' AND label CONTAINS 'R3'")).firstMatch.exists })
        let r3 = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'mgmt.bom.row.' AND label CONTAINS 'R3'")).firstMatch
        guard d.step("a picked line offers Edit, which opens its editor", act: { d.tap(r3); d.tap(d.el("mgmt.bom.row.edit")) }, expect: { d.el("mgmt.bom.edit.mpn").exists }) else { d.shot("no-edit"); return }
        let mpn = d.el("mgmt.bom.edit.mpn")
        d.step("an MPN typed and saved is in the schematic", timeout: 45, act: { d.tap(mpn); d.type(mpn, "PHONE-MPN-1"); d.tap(d.el("mgmt.bom.edit.save")) }, expect: { d.label("Saved in the schematic.").exists })
        d.shot("bom-saved")
        d.step("Undo puts the old value back", timeout: 45, act: { d.tap(d.el("mgmt.bom.edit.undo")) }, expect: { d.label("Put back.").exists })
        d.tap(d.el("mgmt.bom.edit.close"))
        guard d.step("Checks: the sources and the findings", timeout: 90, act: { d.tap(d.el("mgmt.tab.checks")) }, expect: { d.el("mgmt.checks.src.all").exists }) else { d.shot("no-checks"); return }
        Thread.sleep(forTimeInterval: 2); d.shot("checks")
        let finding = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'mgmt.checks.row.'")).firstMatch
        if finding.waitForExistence(timeout: 30) {
            let more = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'mgmt.checks.actions.'")).firstMatch
            d.step("a finding offers Fix with agent", act: { d.tap(more) }, expect: { d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'mgmt.checks.fix.'")).firstMatch.exists })
            d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.1, dy: 0.1)).tap()
            d.tap(finding)
            d.shot("checks-picked")
            if !d.el("mgmt.close").exists { d.tap(d.el("mgmt.tab.checks")) }
        } else { d.note("no findings in this project's checks") }
        d.step("the close button shuts the panel", act: { d.tap(d.el("mgmt.close")) }, expect: { !d.el("mgmt.checks.src.all").exists && d.el("mgmt.tab.bom").exists })
    }

    func test_data_part_info() {
        d = Driver("data-part-info"); defer { d.finish() }
        let thread = d.env["HUB_VIEWER_THREAD"] ?? ""
        d.app.terminate()
        d.app.launchArguments = ["-app.alerts", "<false/>"] // no notification question over the board
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1"].merging(thread.isEmpty ? [:] : ["BACKPLANE_SELECT": "viewer:" + thread, "BACKPLANE_VTAB": "Board"]) { a, _ in a }
        d.app.launch()
        if thread.isEmpty {
            let rows = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.thread.row.'"))
            guard d.step("open a thread", timeout: 30, act: { _ = rows.firstMatch.waitForExistence(timeout: 20); d.tap(rows.firstMatch) }, expect: { d.el("data.thread.viewer").exists }) else { return }
            guard d.step("open the viewer", act: { d.tap(d.el("data.thread.viewer")) }, expect: { d.el("data.vtab.Board").exists }) else { return }
            d.tap(d.el("data.vtab.Board"))
        }
        let surface = d.el("data.viewer.surface"), info = d.el("data.viewer.info"), tabs = d.el("data.vtab.Board")
        guard d.step("the board is drawn", timeout: 40, act: {}, expect: { surface.exists && surface.frame.height > 200 }) else { return }
        Thread.sleep(forTimeInterval: 2) // the plot and the hub's layers settle
        let size = surface.frame, strip = tabs.frame
        func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate { surface.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y)) }
        // a part somewhere on the board: the first point of a grid over its middle whose tap opens an info card
        let spots: [(CGFloat, CGFloat)] = [(0.5, 0.46), (0.3, 0.6), (0.7, 0.6), (0.5, 0.7), (0.4, 0.8), (0.6, 0.8), (0.25, 0.75), (0.75, 0.75)]
        var hit: (CGFloat, CGFloat)?
        guard d.step("a tap on a part opens its info", timeout: 30, act: {
            for s in spots { at(s.0, s.1).tap(); if info.waitForExistence(timeout: 3) { hit = s; break } }
        }, expect: { info.exists }) else { d.shot("no-info"); return }
        d.metrics["part_at"] = hit.map { "\($0.0),\($0.1)" } ?? ""
        d.shot("part-info")
        d.step("the viewer keeps its size", act: {}, expect: { surface.exists && surface.frame == size && tabs.frame == strip })
        let rows = d.app.descendants(matching: .any).matching(identifier: "data.viewer.info.row")
        d.step("its fields are listed", act: {}, expect: { rows.count >= 1 })
        d.metrics["info_rows"] = (0..<rows.count).map { rows.element(boundBy: $0).label }
        d.step("close deselects", act: { d.tap(d.el("data.viewer.info.close")) }, expect: { !info.exists && surface.frame == size })
        if let h = hit {
            d.step("the part again", act: { at(h.0, h.1).tap() }, expect: { info.waitForExistence(timeout: 5) })
            d.step("a tap on empty space deselects", act: { at(0.95, 0.12).tap() }, expect: { !info.exists && surface.exists && surface.frame == size })
        }
        d.shot("after")
    }

    // Switching viewers never shows the last viewer's content: right after a switch the surface holds nothing of the old file (its
    // accessibility value is the hub's keys of what is drawn), then the new file's. Two boards (HUB_VIEWER_THREAD, HUB_VIEWER_THREAD2:
    // threads of two projects with boards) and the kinds of one, tapped fast. (The person saw the previous viewer's files after a switch.)
    func test_data_viewer_switch() {
        d = Driver("data-viewer-switch"); defer { d.finish() }
        let a = d.env["HUB_VIEWER_THREAD"] ?? "", b = d.env["HUB_VIEWER_THREAD2"] ?? ""
        guard !a.isEmpty, !b.isEmpty else { d.block("needs HUB_VIEWER_THREAD and HUB_VIEWER_THREAD2 (two threads of projects with boards)"); return }
        let surface = d.el("data.viewer.surface")
        func shown() -> String { surface.exists ? ((surface.value as? String) ?? "") : "" }
        func open(_ t: String) {
            d.app.terminate(); d.app.launchArguments = ["-app.alerts", "<false/>"]
            d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1", "BACKPLANE_SELECT": "viewer:" + t, "BACKPLANE_VTAB": "Board"]
            d.app.launch()
            // iOS's own notification question, if the app asks it, is answered so it does not cover the viewer
            let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
            let no = springboard.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Don'")).firstMatch
            if no.waitForExistence(timeout: 4) { no.tap() }
        }
        open(a)
        guard d.step("board A is drawn", timeout: 40, act: {}, expect: { shown().hasPrefix("0|") }) else { return }
        let rootA = shown().split(separator: "|").dropFirst().first.map(String.init) ?? ""
        d.metrics["root_a"] = rootA
        // the kinds, fast: Schematic, 3D, Board, Schematic; each switch drops the last kind's content at once
        var stale: [String] = []
        for (tab, want) in [("Schematic", "1|"), ("3D", "2|"), ("Board", "0|"), ("Schematic", "1|")] {
            d.tap(d.el("data.vtab." + tab))
            let now = shown()
            if now.split(separator: "\n").contains(where: { !$0.hasPrefix(want) && !(want == "2|" && $0.hasPrefix("0|")) }) { stale.append("\(tab): \(now)") }
        }
        d.metrics["stale_after_tab_switch"] = stale
        d.step("no tab shows the last tab's content", act: {}, expect: { stale.isEmpty })
        d.step("the last tab tapped (Schematic) is what shows", timeout: 30, act: {}, expect: { let v = shown(); return v.hasPrefix("1|\(rootA)|") && !v.contains("\n") })
        d.shot("a-schematic")
        // A's 3D model, then the other board's 3D view: B's model takes a while (its export), and A's must not stand in for it
        d.tap(d.el("data.vtab.3D"))
        guard d.step("A's model is drawn", timeout: 60, act: {}, expect: { shown().contains("2|\(rootA)|") }) else { return }
        let rows = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.thread.row.'"))
        func go(_ t: String, _ tab: String) {
            d.back(); d.back()
            let row = d.app.buttons["data.thread.row." + t]
            if !row.waitForExistence(timeout: 8) { _ = rows.firstMatch.waitForExistence(timeout: 2) }
            d.tap(row); d.tap(d.el("data.thread.viewer")); d.tap(d.el("data.vtab." + tab))
        }
        go(b, "3D")
        let right = shown(); d.metrics["b_3d_right_after"] = right
        d.step("B's 3D view shows nothing of A right after the switch", act: {}, expect: { !right.contains("|\(rootA)|") })
        d.shot("b-3d-right-after")
        d.step("then B's own board or model", timeout: 60, act: {}, expect: { let v = shown(); return !v.isEmpty && !v.contains("|\(rootA)|") })
        let rootB = shown().split(separator: "|").dropFirst().first.map(String.init) ?? "?"
        d.metrics["root_b"] = rootB
        d.shot("b-3d")
        // fast between the two boards' Board tabs
        for t in [a, b, a] {
            go(t, "Board")
            let other = t == a ? rootB : rootA
            if shown().contains("|\(other)|") { stale.append("thread \(t): \(shown())") }
        }
        d.step("switching threads never shows the other thread's board", act: {}, expect: { stale.isEmpty })
        d.step("the last thread (A) shows its own board", timeout: 40, act: {}, expect: { shown().hasPrefix("0|\(rootA)|") })
        d.shot("a-again")
    }

    // Mech after the 3D tab: the part asked for is drawn (or loading), never the board's model left from the 3D tab and never a black page.
    // HUB_VIEWER_THREAD: a thread of a project with a board and mech/<a STEP> (test/e2e/pixel-hub.mjs's: ecc83 and mech/bracket.step).
    func test_data_mech() {
        d = Driver("data-mech"); defer { d.finish() }
        let t = d.env["HUB_VIEWER_THREAD"] ?? ""
        guard !t.isEmpty else { d.block("needs HUB_VIEWER_THREAD (a thread of a project with a board and a STEP under mech/)"); return }
        d.app.terminate(); d.app.launchArguments = ["-app.alerts", "<false/>"]
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1", "BACKPLANE_SELECT": "viewer:" + t, "BACKPLANE_VTAB": "3D"]
        d.app.launch()
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let no = springboard.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Don'")).firstMatch
        if no.waitForExistence(timeout: 4) { no.tap() }
        let three = d.el("data.viewer.surface"), mech = d.el("data.mech.surface")
        guard d.step("the board's 3D model is drawn", timeout: 60, act: {}, expect: { ((three.value as? String) ?? "").contains("2|") }) else { return }
        d.tap(d.el("data.vtab.Mech"))
        let chip = d.app.buttons.matching(NSPredicate(format: "label ENDSWITH '.step' OR label ENDSWITH '.STEP' OR label ENDSWITH '.stp'")).firstMatch
        guard d.step("Mech lists the part", timeout: 20, act: {}, expect: { chip.exists }) else { return }
        let name = chip.label
        d.tap(chip)
        let value = { (mech.value as? String) ?? "" }
        d.step("right after: loading or the part, never the board's model", act: {}, expect: {
            mech.exists && (d.el("data.viewer.loading").exists || value().hasSuffix("/" + name) || value().contains("/" + name))
        })
        d.metrics["mech_right_after"] = value()
        // drawn means pixels: the share of the surface (sampled every 4 px) that is not the black ground. (On the Nov 7 build Mech held the
        // part's model, watched as `3d-bare`, and drew nothing: a black page.)
        func lit() -> Int {
            guard let cg = mech.screenshot().image.cgImage, let data = cg.dataProvider?.data, let px = CFDataGetBytePtr(data) else { return -1 }
            let bpp = cg.bitsPerPixel / 8; var n = 0
            for y in stride(from: 0, to: cg.height, by: 4) { for x in stride(from: 0, to: cg.width, by: 4) {
                let i = y * cg.bytesPerRow + x * bpp; if Int(px[i]) + Int(px[i + 1]) + Int(px[i + 2]) > 90 { n += 1 } } }
            return n
        }
        d.step("the part is drawn", timeout: 90, act: {}, expect: { value().hasSuffix(name) && lit() > 400 })
        d.metrics["mech_lit_samples"] = lit()
        d.shot("mech")
    }

    func test_downloads() {
        d = Driver("downloads"); defer { d.finish() }
        d.launch(); tab("Threads")
        guard openThread(0) else { return }
        guard openViewer("Files") else { return }
        d.step("the Files list shows the fixture's readme", act: {}, expect: { d.label("readme.txt").exists })
        d.step("open readme.txt", act: { d.tap(d.label("readme.txt")) }, expect: { d.app.staticTexts.matching(NSPredicate(format: "label CONTAINS[c] 'fixture file'")).count > 0 })
        d.shot("file")
    }

    func test_settings() {
        d = Driver("settings"); defer { d.finish() }
        d.launch(); tab("Settings")
        d.step("settings page", act: {}, expect: { d.app.navigationBars.firstMatch.exists })
        var dead: [String] = []; var tapped = 0
        let skip = ["clear", "unpair", "forget", "remove", "delete", "sign out", "quit"]
        let labels = d.app.buttons.allElementsBoundByIndex.compactMap { b -> String? in
            guard b.exists, b.isHittable, b.isEnabled, !b.label.isEmpty else { return nil }
            if skip.contains(where: { b.label.lowercased().contains($0) }) { return nil }
            return b.label
        }
        for l in labels where !["Home", "Threads", "Bots", "Routines", "Settings"].contains(l) {
            let b = d.app.buttons[l].firstMatch
            guard b.exists, b.isHittable else { continue }
            let before = d.app.debugDescription.hashValue
            b.tap(); tapped += 1
            Thread.sleep(forTimeInterval: 0.8)
            let changed = d.app.debugDescription.hashValue != before || d.app.alerts.count > 0 || d.app.sheets.count > 0
            if !changed { dead.append(l) }
            for close in ["Done", "Close", "Cancel", "Back"] { let c = d.app.buttons[close].firstMatch; if c.exists && c.isHittable { c.tap(); break } }
            let nb = d.app.navigationBars.buttons.element(boundBy: 0)
            if d.app.tabBars.count == 0, nb.exists { nb.tap() }
        }
        d.metrics["dead_controls"] = dead; d.metrics["controls_tapped"] = tapped
        d.steps.append(["do": "tap every settings control", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": 0, "ok": dead.isEmpty])
        if !dead.isEmpty { d.failed = true; d.note("dead controls: \(dead)") }
        d.shot("settings")
    }

    func test_reconnect() {
        d = Driver("reconnect"); defer { d.finish() }
        guard ProcessInfo.processInfo.environment["HUB_CTL"] != nil else { d = Driver("reconnect"); d.block("HUB_CTL (the fixture's control endpoint) is not set"); return }
        d.launch(); tab("Threads")
        guard openThread(0) else { return }
        let comp = d.el("thread.composer"); d.tap(comp); d.type(comp, "draft over a sleep")
        d.step("the hub drops every connection for 30 s", act: { _ = d.ctl("/ctl/cut?secs=30") }, expect: { d.label("Offline").exists || d.label("reconnecting").exists || d.label("Cannot reach").exists })
        d.shot("offline")
        d.step("the app reconnects", timeout: 90, act: {}, expect: { !d.label("Offline").exists && !d.label("Cannot reach").exists })
        let kept = (comp.value as? String ?? "").contains("draft over a sleep")
        d.steps.append(["do": "the draft is kept", "tap_epoch_ms": (Date().timeIntervalSince1970 * 1000).rounded(), "tap_ms": 0, "result_ms": 0, "ok": kept])
        if !kept { d.failed = true }
        d.shot("back")
    }

    func test_long_session() {
        d = Driver("long-session"); defer { d.finish() }
        // the fixture starts 20 long-streaming stand-in agents (serve-fixture: POST /ctl/agents?count=20)
        let agents = d.ctl("/ctl/agents?count=20")
        d.metrics["agents_started"] = agents
        if !agents { d.note("could not start the 20 simulated agents (HUB_CTL /ctl/agents refused): long session ran without them") }
        d.launch(); tab("Threads")
        let secs = Double(ProcessInfo.processInfo.environment["LONG_SECS"] ?? "") ?? 300
        let t0 = CFAbsoluteTimeGetCurrent(); var n = 0
        while CFAbsoluteTimeGetCurrent() - t0 < secs {
            guard openThread(n % 20, timeout: 60) else { break }
            d.app.swipeUp(); let comp = d.el("thread.composer"); d.tap(comp); d.type(comp, "@"); d.type(comp, XCUIKeyboardKey.delete.rawValue)
            back(); n += 1
        }
        d.metrics["cycles"] = n
        d.note("memory is sampled by run.sh (footprint every 30 s into long-session.mem.csv)")
        d.shot("end")
    }

    // A live buy thread's Order card (test/order/live_ios.sh): opened on BUY_THREAD, Buy now opens Safari on the order server's page, whose test
    // checkout pays the Stripe double; then the card in the app says Paid.
    func test_order_card() {
        d = Driver("order-card"); defer { d.finish() }
        d.app.terminate()
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": d.env["BUY_THREAD"] ?? "", "BACKPLANE_PERFORMANCE": "1"]
        d.app.launch(); d.skipTour()
        guard d.step("the Order card on the buy thread", timeout: 40, act: {}, expect: { d.el("thread.order").exists }) else { d.shot("no-card"); return }
        d.step("the customs line", act: {}, expect: { d.label("Includes import VAT").exists })
        d.step("Buy now on the card", act: {}, expect: { d.el("thread.order.pay").exists })
        d.step("the hub's note to the agent is not shown", act: {}, expect: { !d.label("[Backplane] The quote is posted").exists })
        d.shot("order-card")
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        d.step("Buy now opens Safari", timeout: 30, act: { d.tap(d.el("thread.order.pay")) }, expect: { safari.state == .runningForeground })
        sleep(8); d.shot("browser")
        d.app.activate()
        d.step("the card says Paid", timeout: 60, act: {}, expect: { d.label("Paid: your order").exists })
        d.shot("paid")
    }

    // Terminals (feature `terms`; scripts/mobile/ios-term-rig.sh, rig-seed.ts): the chat terminal's card in a thread, open full screen, type with the soft keyboard,
    // rotate (the pty's size follows), lose the connection while the shell prints and get it back, stop it; then the project's Terminals screen and a new shell.
    // env: TERM_THREAD, TERM_PROJECT (rig-seed.ts), HUB_CTL (the relay's control port).
    // lane 2: a subagent's own view (feature subview), opened from its Background work row while it works and from its fold's Agent row after it ended; Back returns.
    // The rig's thread (TERM_THREAD) runs the stand-in's `agents:2 agentsteps:3 subwork:MS` turn, started by ios-sub-journey.sh.
    func test_subagent() {
        d = Driver("subagent"); defer { d.finish() }
        let lbl = { (id: String) -> String in let e = self.d.el(id); return e.exists ? e.label : "" }
        let pre = { (p: String) in self.d.app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", p)).firstMatch }
        d.app.terminate()
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": d.env["TERM_THREAD"] ?? "", "BACKPLANE_PERFORMANCE": "1"]
        d.app.launch(); d.skipTour()
        let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard"); if sb.buttons["Allow"].waitForExistence(timeout: 6) { sb.buttons["Allow"].tap() }
        guard d.step("a subagent at work in Background work", timeout: 40, act: {}, expect: { pre("data.work.sub.").exists }) else { return }
        sleep(2); d.shot("1-panel")
        guard d.step("its row opens its own view", timeout: 15, act: { d.tap(pre("data.work.sub.")) }, expect: { d.el("data.sub.list").exists && lbl("data.sub.state").contains("working") }) else { return }
        let meta = { lbl("data.sub.meta") }; let m0 = meta()
        d.shot("2-sub-live")
        d.step("new steps arrive while it works", timeout: 20, act: {}, expect: { meta() != m0 && meta().contains("steps") })
        d.shot("3-sub-live-later")
        d.step("Back returns to the thread", timeout: 10, act: { d.tap(d.app.navigationBars.buttons.firstMatch) }, expect: { !d.el("data.sub.list").exists && pre("data.work.").exists })
        d.shot("4-back")
        guard d.step("the turn ends", timeout: 240, act: {}, expect: { d.label("2 tool calls · Agent").exists }) else { return }
        // (the fold's container names every row inside it data.entry.tool: the Agent row is found by its words)
        let agentRow = { self.d.app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "Agent, ")).firstMatch }
        d.step("its fold opens", timeout: 10, act: { d.tap(d.label("2 tool calls · Agent")) }, expect: { agentRow().exists })
        d.shot("5-fold-open")
        d.step("the fold's Agent row opens the ended subagent", timeout: 15, act: { d.tap(agentRow()) }, expect: { lbl("data.sub.state").contains("completed") })
        sleep(1); d.shot("6-sub-ended")
        d.step("Back again", timeout: 10, act: { d.tap(d.app.navigationBars.buttons.firstMatch) }, expect: { !d.el("data.sub.list").exists })
        d.shot("7-back")
    }

    func test_terminal() {
        d = Driver("terminal"); defer { d.finish() }
        let screen = { self.d.el("term.screen") }
        let text = { (screen().value as? String) ?? "" }
        func sizes(_ t: String) -> (Int, Int)? {
            for l in t.split(separator: "\n").reversed() { let p = l.split(separator: " "); if p.count == 2, let r = Int(p[0]), let c = Int(p[1]) { return (c, r) } }
            return nil
        }
        d.app.terminate()
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": d.env["TERM_THREAD"] ?? "", "BACKPLANE_PERFORMANCE": "1"]
        d.app.launch(); d.skipTour()
        // the system's notification question (a fresh simulator): Allow
        let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let allow = sb.buttons["Allow"]
        if allow.waitForExistence(timeout: 8) { allow.tap() }
        guard d.step("the chat terminal's card", timeout: 40, act: {}, expect: { d.el("data.entry.term").exists && ((d.el("term.card.screen").value as? String) ?? "").contains("card line 3") }) else { return }
        d.step("the card says its command is done", act: {}, expect: { d.label("done 0").exists })
        d.shot("1-card")
        guard d.step("a tap opens it full screen", act: { d.tap(d.el("data.entry.term")) }, expect: { screen().exists }) else { return }
        d.step("the soft keyboard is up with the accessory row", timeout: 10, act: {}, expect: { d.app.keyboards.firstMatch.exists && d.el("term.key.esc").exists })
        d.shot("2-full-screen")
        d.step("ls shows the folder", timeout: 20, act: { d.app.typeText("ls\n") }, expect: { text().contains("alpha.txt") && text().contains("gamma.txt") })
        d.shot("3-ls")
        d.step("Ctrl is sticky: Ctrl then c ends a running sleep", timeout: 20, act: { d.app.typeText("sleep 30\n"); sleep(1); d.tap(d.el("term.key.ctrl")); d.app.typeText("c") }, expect: { text().contains("^C") || !text().hasSuffix("sleep 30\n") })
        d.step("stty size in portrait", timeout: 20, act: { d.app.typeText("clear; stty size\n") }, expect: { sizes(text()) != nil })
        let portrait = sizes(text())
        d.shot("4-portrait")
        XCUIDevice.shared.orientation = .landscapeLeft
        d.step("landscape: the pty has the new size", timeout: 20, act: { sleep(2); d.app.typeText("clear; stty size\n") }, expect: { if let a = sizes(text()), let p = portrait { return a.0 > p.0 && a.1 < p.1 }; return false })
        d.shot("5-landscape")
        XCUIDevice.shared.orientation = .portrait; sleep(2)
        d.step("the connection drops while the shell prints", timeout: 30, act: { d.app.typeText("clear; sleep 10; echo AWAY-OUTPUT\n"); sleep(1); _ = d.ctl("/cut") }, expect: { true })
        sleep(3); d.shot("6-offline")
        sleep(11); _ = d.ctl("/heal")
        d.step("back online: the output printed while away appears, nothing lost", timeout: 60, act: {}, expect: { text().contains("AWAY-OUTPUT") })
        d.shot("7-reconnected")
        d.step("Stop hangs it up", timeout: 20, act: { d.tap(d.el("term.stop")) }, expect: { d.el("term.state").label.contains("stopped") })
        d.shot("8-stopped")
        d.tap(d.el("term.close"))
        d.step("the card says stopped", timeout: 20, act: {}, expect: { d.el("term.card.state").exists && d.el("term.card.state").label.contains("stopped") })
        d.shot("9-card-stopped")
        back()
        let tbtn = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.terms.'")).firstMatch
        d.step("the project's Terminals screen", timeout: 20, act: { d.tap(tbtn) }, expect: { d.el("terms.new").exists && d.el("terms.row").exists })
        d.shot("10-terminals")
        d.step("New shell opens a shell full screen", timeout: 30, act: { d.tap(d.el("terms.new")) }, expect: { screen().exists })
        d.step("the new shell runs a command", timeout: 20, act: { d.app.typeText("echo NEW-SHELL-$((6*7))\n") }, expect: { text().contains("NEW-SHELL-42") })
        d.shot("11-new-shell")
    }

    // Search and find on a hub from scripts/mobile/data-hub.sh started with SEARCH=1 (thread t4 "Find": 70 messages, "quasar" in m2, m30, m55, m68; once in t1):
    // the home search lists what was said under "Messages"; a tap opens the thread at the message (older pages read), marked; the find bar counts,
    // steps (newest first, wrapping) and closes, which clears the mark.
    // Settings: the top level's groups, Accounts & Usage with a bar a window (the stub hub's sample accounts), a search, and a page (Appearance)
    func test_data_settings() {
        d = Driver("data-settings"); defer { d.finish() }
        d.launch()
        let sbAlert = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if sbAlert.waitForExistence(timeout: 5) { sbAlert.tap() }
        // a narrow bar folds the gear into its More menu
        func openSettings() { let g = d.el("data.settings"); if g.waitForExistence(timeout: 15), g.isHittable { d.tap(g) } else { d.app.buttons["More"].firstMatch.tap(); let s = d.app.buttons["Settings"].firstMatch; if s.waitForExistence(timeout: 5) { s.tap() } } }
        guard d.step("Settings", timeout: 25, act: { openSettings() }, expect: { d.el("settings.appearance").waitForExistence(timeout: 8) && d.el("settings.accounts").exists }) else { return }
        sleep(2); d.shot("1-top")
        guard d.step("Accounts & Usage", act: { d.tap(d.el("settings.accounts")) }, expect: { d.el("accounts.person.person@example.com").waitForExistence(timeout: 8) && d.el("accounts.person.alex@example.net").exists && d.el("accounts.login.h").exists }) else { return }
        sleep(1); d.shot("2-accounts-usage")
        d.app.navigationBars.buttons.element(boundBy: 0).tap()
        let search = d.el("settings.search")
        d.step("search: text", act: { d.tap(search); search.typeText("text") }, expect: { d.label("Text size").exists })
        sleep(1); d.shot("3-search")
        d.step("a hit opens its page", act: { d.tap(d.label("Text size")) }, expect: { d.el("settings.textsize").waitForExistence(timeout: 5) && d.el("settings.lang").exists })
        sleep(1); d.shot("4-appearance")
        d.app.navigationBars.buttons.element(boundBy: 0).tap()
        search.clearIfThere()
        d.step("Notifications holds the alerts switch", act: { d.tap(d.el("settings.notifications")) }, expect: { d.el("settings.alerts").waitForExistence(timeout: 5) })
        sleep(1); d.shot("5-notifications")
    }

    func test_data_search() {
        d = Driver("data-search"); defer { d.finish() }
        d.launch()
        let sbAlert = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Allow"]
        if sbAlert.waitForExistence(timeout: 5) { sbAlert.tap() }
        let search = d.el("data.search")
        guard d.step("the list", timeout: 25, act: {}, expect: { search.exists }) else { return }
        d.step("search: what was said", act: { d.tap(search); search.typeText("quasar") },
               expect: { d.el("data.search.messages").exists && d.el("data.search.message.t4.m30").exists && d.el("data.search.message.t1.m3").exists })
        d.step("you said / agent said, the thread and project", act: {}, expect: { d.label("agent said · Find · demo").exists && d.label("you said · Fix the ecc83 board · demo").exists })
        d.shot("1-home-messages")
        let marked = d.el("data.thread.marked")
        guard d.step("a hit opens its thread at the message, older pages read, marked", timeout: 25, act: { d.tap(d.el("data.search.message.t4.m30")) },
                     expect: { marked.exists && d.label("The Quasar pad pitch").exists }) else { return }
        sleep(1); d.shot("2-opened-at-hit")
        guard d.step("Find in thread", act: { d.tap(d.el("data.thread.more")); d.tap(d.app.buttons["Find in thread"]) }, expect: { d.el("data.find.bar").waitForExistence(timeout: 5) }) else { return }
        let bar = d.el("data.find.bar"), count = d.el("data.find.count")
        func says(_ s: String) -> Bool { count.label == s }
        d.step("typing finds every match, the newest first", act: { d.type(bar, "quasar") }, expect: { says("4 of 4") && d.label("DRC is clean around the quasar").exists && marked.exists })
        sleep(1); d.shot("3-find-newest")
        d.step("previous", act: { d.tap(d.el("data.find.prev")) }, expect: { says("3 of 4") && d.label("Placed the quasar connector").exists })
        d.step("previous again", act: { d.tap(d.el("data.find.prev")) }, expect: { says("2 of 4") })
        d.step("previous to the oldest (older pages read)", timeout: 25, act: { d.tap(d.el("data.find.prev")) }, expect: { says("1 of 4") && d.label("Check the quasar footprint").isHittable })
        sleep(1); d.shot("4-find-oldest")
        d.step("previous wraps to the newest", act: { d.tap(d.el("data.find.prev")) }, expect: { says("4 of 4") })
        d.step("next wraps to the oldest", act: { d.tap(d.el("data.find.next")) }, expect: { says("1 of 4") })
        d.step("nothing matches", act: { d.type(bar, "zz") }, expect: { says("0 of 0") && !marked.exists })
        d.shot("5-find-none")
        d.step("close clears the mark", act: { d.tap(d.el("data.find.close")) }, expect: { !bar.exists && !marked.exists })
        d.shot("6-find-closed")
    }

    // The app in Japanese (docs/i18n/README.md): I18N_MODE=auto, a simulator whose language is Japanese and the setting left on Automatic, first unpaired
    // (the pairing screen, then a real pairing); else (settings) an English simulator where Settings › Language › 日本語 is chosen by hand. Then every
    // screen a person sees first: the list, a thread and its composer, its menu, the viewer's kinds, a bot, a room, the hub page and Add a hub. Pictures
    // only: what is English, clipped or tofu is judged by looking at them. Rig: scripts/mobile/ios-i18n-journey.sh (data-hub.sh's demo hub).
    func test_data_i18n() {
        d = Driver("data-i18n"); defer { d.finish() }
        let d = self.d!   // the closures below capture the driver, not self
        let auto = d.env["I18N_MODE"] == "auto"
        let p = auto ? "auto-" : "ja-"
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        func sysAlert() { for w in ["Allow", "許可", "Don’t Allow", "許可しない"] { let b = springboard.buttons[w]; if b.exists { b.tap(); return } } }
        func any(_ ws: [String]) -> XCUIElement? { ws.lazy.map { d.app.buttons[$0] }.first { $0.exists } }
        func skip() { for _ in 0..<4 { if let b = any(["Skip", "スキップ"]) { b.tap(); sleep(1) } } }
        func back() { let b = d.app.navigationBars.buttons.element(boundBy: 0); if b.exists { b.tap(); sleep(1) } }
        func shot(_ n: String) { sleep(1); d.shot(p + n) }
        let rows = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.thread.row.'"))
        d.app.terminate(); d.app.launchArguments = ["-app.alerts", "<false/>"]
        if auto {
            d.app.launchEnvironment = ["BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
            let addr = d.el("pair.address")
            guard d.step("the pairing screen", timeout: 20, act: {}, expect: { addr.exists }) else { return }
            shot("00-pair")
            d.step("type the pairing link", act: { d.tap(addr); d.type(addr, d.link) }, expect: { d.el("pair.connect").isEnabled })
            shot("01-pair-typed")
            d.step("connect", timeout: 30, act: { d.tap(d.el("pair.connect")) }, expect: { rows.firstMatch.exists || any(["スキップ", "Skip"]) != nil })
        } else {
            d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_PERFORMANCE": "1"]; d.app.launch()
        }
        sleep(2); sysAlert(); skip()
        guard d.step("the list", timeout: 30, act: {}, expect: { rows.firstMatch.exists }) else { return }
        let lang = d.el("settings.lang")
        guard d.step("Settings", act: { d.tap(d.el("data.settings")) }, expect: { d.el("settings.appearance").waitForExistence(timeout: 8) }) else { return }
        shot("02a-settings-top")
        guard d.step("Settings › Appearance", act: { d.tap(d.el("settings.appearance")) }, expect: { lang.waitForExistence(timeout: 8) }) else { return }
        if auto {
            d.step("Automatic is on, and the app is Japanese", act: {}, expect: { lang.buttons["自動"].isSelected && d.label("言語").exists })
        } else {
            shot("00-settings-english")
            d.step("Language › 日本語", act: { d.tap(lang.buttons["日本語"]) }, expect: { lang.buttons["日本語"].isSelected && d.label("言語").exists })
        }
        shot("02-settings")
        back()
        d.step("Settings › Hubs", act: { d.tap(d.el("settings.hubs")) }, expect: { d.el("settings.hub").waitForExistence(timeout: 8) })
        shot("03-settings-hubs")
        d.step("the hub page", act: { d.tap(d.el("settings.hub")) }, expect: { d.app.navigationBars.count > 0 && !d.el("settings.hub").exists })
        shot("05-hub"); back(); back(); back()
        d.step("back to the list", act: {}, expect: { rows.firstMatch.waitForExistence(timeout: 8) })
        shot("06-home")
        let search = d.el("data.search")
        if search.exists { d.tap(search); d.type(search, "zzqq"); shot("07-search-none"); search.clearIfThere(); search.typeText("\n"); sleep(1) }
        let menu = d.el("data.hub")
        if menu.exists { menu.tap(); shot("08-hub-menu"); d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6)).tap(); sleep(1) }
        let t1 = rows.containing(NSPredicate(format: "label CONTAINS 'ecc83'")).firstMatch
        guard d.step("open a thread", act: { d.tap(t1.exists ? t1 : rows.firstMatch) }, expect: { d.el("thread.composer").waitForExistence(timeout: 10) }) else { return }
        shot("10-thread")
        let comp = d.el("thread.composer")
        d.step("type in the composer", act: { d.tap(comp); d.type(comp, "ボードを確認して") }, expect: { d.el("thread.send").isEnabled })
        shot("11-composer")
        d.step("send, the stand-in answers", timeout: 30, act: { d.tap(d.el("thread.send")) }, expect: { d.label("ボードを確認して").exists })
        sleep(4); shot("12-answered")
        d.step("the thread's menu", act: { d.tap(d.el("data.thread.more")) }, expect: { d.app.buttons.count > 0 })
        shot("13-thread-menu"); d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.6)).tap(); sleep(1)   // beside the menu, never the cart
        if d.step("the viewer", timeout: 20, act: { d.tap(d.el("data.thread.viewer")) }, expect: { d.el("data.vtab.Board").exists || d.el("data.viewer.surface").exists }) {
            sleep(2); shot("20-viewer-files")
            for (i, (k, wait)) in [("Board", 5), ("Schematic", 4), ("3D", 8), ("Mech", 10), ("Diff", 3)].enumerated() {
                let tb = d.el("data.vtab." + k); guard tb.exists else { d.note("no viewer tab \(k)"); continue }
                tb.tap(); sleep(UInt32(wait)); shot("2\(i + 1)-viewer-\(k.lowercased())")
            }
            let parts = d.el("data.viewer.parts"); if parts.exists { parts.tap(); shot("26-viewer-parts"); back() }
            back()
        }
        d.step("back to the list for the bot", act: { for _ in 0..<4 where !d.el("data.settings").exists { back() } }, expect: { d.el("data.settings").waitForExistence(timeout: 8) })
        let bot = d.app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'data.bot.'")).firstMatch
        if d.step("a bot", timeout: 15, act: { for _ in 0..<3 where !bot.isHittable { d.app.swipeUp() }; d.tap(bot) }, expect: { d.el("thread.composer").waitForExistence(timeout: 8) && !d.el("data.settings").exists }) { shot("30-bot"); back() }
        let room = d.app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'data.room.' AND NOT identifier BEGINSWITH 'data.room.composer' AND NOT identifier BEGINSWITH 'data.room.post'")).firstMatch
        if d.step("a room", timeout: 15, act: { for _ in 0..<3 where !room.isHittable { d.app.swipeUp() }; d.tap(room) }, expect: { d.el("data.room.composer").waitForExistence(timeout: 8) }) { shot("31-room"); back() }
        d.app.swipeUp(); shot("32-list-end")
        if !auto, d.el("data.hub").exists {
            d.step("Add a hub (the pairing screen)", act: { d.app.swipeDown(); d.el("data.hub").tap(); d.tap(d.el("data.hub.add")) }, expect: { d.el("pair.address").waitForExistence(timeout: 8) })
            shot("40-pair-sheet"); d.el("pair.cancel").tapIfThere()
        }
    }

    // Messages interrupt by default (docs/PHONE-DATA.md `thread.queue`): a message sent while a stand-in turn runs is taken at once (no queue row), and with
    // the hub cut off the phone keeps what is written in its outbox (Unsent rows, Edit and Remove, kept across a relaunch) and sends the rest when it is back.
    // Rig: scripts/mobile/ios-interrupt-journey.sh (a hub behind a relay that HUB_CTL /cut and /heal cut; INTERRUPT_THREAD a thread with no messages yet).
    func test_interrupt_outbox() {
        d = Driver("interrupt-outbox"); defer { d.finish() }
        let env = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": d.env["INTERRUPT_THREAD"] ?? "", "BACKPLANE_PERFORMANCE": "1"]
        func start() { d.app.terminate(); d.app.launchEnvironment = env; d.app.launch(); d.skipTour()
            let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"]; if allow.waitForExistence(timeout: 5) { allow.tap() } }
        start()
        let comp = d.el("thread.composer")
        let unsent = d.app.buttons.matching(identifier: "queue.u-edit")   // one Edit per Unsent row
        let texts = d.app.staticTexts.matching(identifier: "queue.text"), removes = d.app.buttons.matching(identifier: "queue.u-remove")
        func say(_ t: String) { d.tap(comp); d.type(comp, t); d.tap(d.el("thread.send")) }
        func user(_ t: String) -> XCUIElement { d.app.descendants(matching: .any).matching(identifier: "data.entry.user").containing(NSPredicate(format: "label CONTAINS %@", t)).firstMatch }
        guard d.step("the thread is open", timeout: 30, act: {}, expect: { comp.exists }) else { return }
        // (a) a turn that runs until it is stopped, then a message into it
        guard d.step("a turn runs", timeout: 30, act: { say("mode:stop hold") }, expect: { d.el("data.thread.state").label.contains("working") }) else { return }
        d.step("a message sent while it runs is taken at once: in the conversation, no queue row", timeout: 15, act: { say("into the running turn") },
               expect: { user("into the running turn").exists && !d.el("thread.queue").exists })
        sleep(2)
        d.step("still no queue row two seconds on", act: {}, expect: { !d.el("thread.queue").exists && user("into the running turn").exists })
        d.shot("a-taken-at-once")
        d.tap(d.el("thread.send"))   // Stop: the composer is empty while the turn runs
        d.step("the turn is stopped", timeout: 30, act: {}, expect: { !d.el("data.thread.state").label.contains("working") })
        // (b) the hub cut off: three messages wait as Unsent
        d.step("the hub is cut off", timeout: 30, act: { _ = d.ctl("/cut") }, expect: { d.label("Offline").exists || d.label("Connecting to").exists })
        say("unsent one"); say("unsent two"); say("unsent three")
        d.step("three Unsent rows in the strip, none in the conversation", timeout: 10, act: {},
               expect: { unsent.count == 3 && d.label("UNSENT").exists && !user("unsent one").exists })
        d.shot("b1-three-unsent")
        d.step("Edit puts the first back in the draft and out of the strip", act: { d.tap(unsent.element(boundBy: 0)) },
               expect: { unsent.count == 2 && ((comp.value as? String) ?? "").contains("unsent one") })
        d.shot("b2-edited")
        d.step("Remove drops the second", act: { d.tap(removes.element(boundBy: 0)) }, expect: { unsent.count == 1 })
        d.tap(comp); d.type(comp, ", edited"); d.tap(d.el("thread.send"))
        d.step("the edited one waits again, after the third", act: {}, expect: { unsent.count == 2 && texts.count == 2 && texts.element(boundBy: 1).label.contains("edited") })
        d.shot("b3-removed-and-resent")
        start()
        d.step("the outbox is kept across a relaunch (on disk)", timeout: 20, act: {}, expect: { comp.exists && unsent.count == 2 })
        d.shot("b4-after-relaunch")
        d.step("the hub is back: the rest delivers, in order, and the strip empties", timeout: 60, act: { _ = d.ctl("/heal") },
               expect: { unsent.count == 0 && user("unsent three").exists && user("unsent one, edited").exists })
        d.step("the removed one never went", act: {}, expect: { !user("unsent two").exists })
        let three = user("unsent three").exists ? user("unsent three").frame.minY : -1, one = user("unsent one, edited").exists ? user("unsent one, edited").frame.minY : -1
        d.metrics["order_ok"] = three >= 0 && three < one
        if !(three >= 0 && three < one) { d.failed = true; d.note("order: three at \(three), edited one at \(one)") }
        d.shot("b5-delivered")
    }

    // Every send cuts into the running turn (the two-hub rig, scripts/mobile/ios-interrupt-two.sh): HUB_CTL is the rig's ctl.py
    // (/cutA /healA: the link between the hubs; /cutB /healB: this app's link to its hub; /send, /helper: a message by data/1 or the Helper's thread_send;
    // /now?w=A|B&s=TEXT: 200 once that hub's stand-in took the message holding TEXT as an interrupt (a NOW line)). LOCAL_THREAD, FAR_THREAD.
    func test_interrupt_everywhere() {
        d = Driver("interrupt-everywhere"); defer { d.finish() }
        let local = d.env["LOCAL_THREAD"] ?? "tb", far = d.env["FAR_THREAD"] ?? ""
        func start(_ sel: String) { d.app.terminate(); d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": sel, "BACKPLANE_PERFORMANCE": "1"]; d.app.launch(); d.skipTour()
            let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"]; if allow.waitForExistence(timeout: 3) { allow.tap() } }
        let comp = d.el("thread.composer")
        let unsent = d.app.buttons.matching(identifier: "queue.u-edit")
        let tags = d.app.staticTexts.matching(identifier: "queue.tag")
        func say(_ t: String) { d.tap(comp); d.type(comp, t); d.tap(d.el("thread.send")) }
        func user(_ t: String) -> XCUIElement { d.app.descendants(matching: .any).matching(identifier: "data.entry.user").containing(NSPredicate(format: "label CONTAINS %@", t)).firstMatch }
        func working() -> Bool { d.el("data.thread.state").exists && d.el("data.thread.state").label.contains("working") }
        func q(_ s: String) -> String { s.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? s }
        func now(_ w: String, _ t: String) -> Bool { d.ctl("/now?w=\(w)&s=\(q(t))") }
        func timed(_ key: String, _ name: String, timeout: TimeInterval = 10, act: () -> Void, expect: () -> Bool) {
            let t0 = CFAbsoluteTimeGetCurrent(); let ok = d.step(name, timeout: timeout, act: act, expect: expect); d.metrics[key + "_ms"] = ok ? d.ms(t0) : -1 }

        // 1. Local work, a turn held running: a send from the app cuts in at once
        start(local)
        guard d.step("Local work is open", timeout: 30, act: {}, expect: { comp.exists }) else { return }
        guard d.step("1: a turn runs in Local work", timeout: 30, act: { say("s1 start local") }, expect: { working() }) else { return }
        sleep(3)
        timed("s1_shown", "1: the send shows in the conversation, no queue row", act: { say("s1 cut in fresh") }, expect: { user("s1 cut in fresh").exists && !d.el("thread.queue").exists })
        timed("s1_now", "1: the stand-in took it as an interrupt (NOW)", act: {}, expect: { now("B", "s1 cut in fresh") })
        // the new reply's live text keeps its first words: it starts at word 0 ("fresh0 fresh1 ...")
        let fresh = d.app.descendants(matching: .any).matching(identifier: "data.entry.assistant").containing(NSPredicate(format: "label CONTAINS 'fresh'")).firstMatch
        timed("s1_word0", "1: the new reply's live text starts at word 0", timeout: 15, act: {}, expect: { fresh.exists && fresh.label.contains("fresh0 fresh1") })
        if fresh.exists { d.note("1: new reply live text starts: \(String(fresh.label.prefix(60)))") }
        d.shot("1-local-interrupt")

        // 4. the Helper's thread_send into Local work's running turn: shown at once, as an interrupt
        d.step("4: the Helper's turn runs (its MCP url is known)", timeout: 30, act: { _ = d.ctl("/send?thread=th&text=\(q("s4 helper start"))") }, expect: { d.ctl("/mcp?t=th") })
        d.step("4: Local work is still running", timeout: 20, act: {}, expect: { working() })
        timed("s4_shown", "4: the Helper's message shows in Local work at once", act: { _ = d.ctl("/helper?text=\(q("s4 from the helper"))") },
              expect: { d.label("s4 from the helper").exists && !d.el("thread.queue").exists })
        timed("s4_now", "4: the stand-in took it as an interrupt (NOW)", act: {}, expect: { now("B", "s4 from the helper") })
        d.shot("4-helper-steered")

        // 5. the app cut off from its hub while the turn runs: Unsent; back: delivered as an interrupt
        d.step("5: Local work is still running", timeout: 20, act: {}, expect: { working() })
        d.step("5: the app's link to its hub is cut", timeout: 40, act: { _ = d.ctl("/cutB") }, expect: { d.label("Offline").exists || d.label("Connecting to").exists })
        say("s5 sent offline")
        d.step("5: it shows Unsent, not in the conversation", timeout: 10, act: {}, expect: { unsent.count == 1 && d.label("UNSENT").exists && !user("s5 sent offline").exists })
        d.shot("5a-offline-unsent")
        sleep(3)
        d.step("5: still nothing delivered while offline", act: {}, expect: { !now("B", "s5 sent offline") && unsent.count == 1 })
        timed("s5_delivered", "5: the link is back: it delivers and the strip empties", timeout: 60, act: { _ = d.ctl("/healB") }, expect: { unsent.count == 0 && user("s5 sent offline").exists })
        timed("s5_now", "5: the stand-in took it as an interrupt (NOW)", act: {}, expect: { now("B", "s5 sent offline") })
        d.shot("5b-reconnected-delivered")
        _ = d.ctl("/send?thread=th&text=stop") // (nothing: the turns run out by themselves)

        // 2. Far work (on hub A), opened by its id: a turn, then a send that cuts in
        guard !far.isEmpty else { d.block("no FAR_THREAD"); return }
        start(far)
        guard d.step("Far work is open", timeout: 30, act: {}, expect: { comp.exists }) else { return }
        d.shot("2a-far-open")
        let refused = d.app.staticTexts.matching(identifier: "queue.error").firstMatch
        let ran = d.step("2: a turn runs in Far work", timeout: 30, act: { say("s2 start alpha") }, expect: { d.ctl("/log?w=A&s=s2%20start%20alpha") || refused.exists })
        if refused.exists { d.note("2: the hub refused the send to the far thread: \(refused.label)"); d.metrics["far_refused"] = refused.label; d.shot("2b-far-refused"); d.failed = true; return }
        guard ran else { return }
        sleep(4)
        timed("s2_now", "2: hub A's stand-in took the cut-in as an interrupt (NOW)", act: { say("s2 cut in bravo") }, expect: { now("A", "s2 cut in bravo") || refused.exists })
        if refused.exists { d.note("2: refused: \(refused.label)"); d.shot("2b-far-refused"); d.failed = true; return }
        d.metrics["s2_shown_live"] = user("s2 cut in bravo").exists ? 1 : 0 // a mirrored thread gets no live pushes on the phone (a known gap)
        start(far) // re-open to see the new entries
        d.step("2: re-opened, the cut-in shows in Far work", timeout: 30, act: {}, expect: { user("s2 cut in bravo").exists })
        d.shot("2b-far-interrupt")

        // 3. the link to the far machine down, its turn still running: Unsent; link back: delivered as an interrupt at once
        d.step("3: hub A's bravo turn is still running", act: {}, expect: { !d.ctl("/log?w=A&s=STREAMED%20bravo") })
        _ = d.ctl("/cutA"); sleep(8)
        say("s3 while link down")
        d.step("3: it shows Unsent (the hub holds it)", timeout: 30, act: {}, expect: { (0..<tags.count).contains { tags.element(boundBy: $0).label.uppercased().contains("UNSENT") } })
        d.shot("3a-far-link-down-unsent")
        sleep(4)
        d.step("3: nothing reached hub A while the link is down", act: {}, expect: { !d.ctl("/log?w=A&s=\(q("s3 while link down"))") && !d.ctl("/log?w=A&s=STREAMED%20bravo") })
        timed("s3_now", "3: the link is back: hub A's stand-in takes it as an interrupt", timeout: 30, act: { _ = d.ctl("/healA") }, expect: { now("A", "s3 while link down") })
        d.step("3: the Unsent row is gone", timeout: 15, act: {}, expect: { !(0..<tags.count).contains { tags.element(boundBy: $0).label.uppercased().contains("UNSENT") } })
        d.shot("3b-far-link-back-delivered")
    }

    // Clone from git (docs/CLONE.md) on a Rust hub of our own (scripts/mobile/ios-clone-journey.sh: a stand-in gh that starts signed out and signs in
    // as "alex" by its device code, a temp HOME whose ~/Documents/kit holds something). CLONE_REPO: a large local bare repository with a KiCad project
    // (file:///...), CLONE_REPO2: a small one without. Sign in, suggestions, the destination and its refusal, Cancel, Try again, the notes, its
    // thread; then `/project <address> <message>` in the composer opens Clone on it and the clone's thread gets the message.
    func test_data_clone() {
        d = Driver("data-clone"); defer { d.finish() }
        let d = self.d!
        let repo = d.env["CLONE_REPO"] ?? "", repo2 = d.env["CLONE_REPO2"] ?? ""
        guard !repo.isEmpty, !repo2.isEmpty else { d.block("CLONE_REPO and CLONE_REPO2 are not set"); return }
        func lab(_ id: String) -> String { let e = d.el(id); return e.exists ? e.label : "" }   // never read a missing element (XCUITest fails the test at once)
        func val(_ id: String) -> String { let e = d.el(id); return e.exists ? (e.value as? String ?? "") : "" }
        func clear(_ f: XCUIElement) { d.tap(f); let n = (f.value as? String)?.count ?? 0; if n > 0 { f.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: n + 2)) } }
        d.launch()
        guard d.step("Add project", act: { d.hold(d.el("data.new")); d.tap(d.el("data.project.add")) }, expect: { d.el("data.project.mode.clone").waitForExistence(timeout: 10) }) else { return }
        d.shot("sheet")
        guard d.step("Clone from git", act: { d.tap(d.el("data.project.mode.clone")) }, expect: { d.el("data.clone.repo").exists }) else { return }
        d.step("signed out: the hint and Sign in", timeout: 25, act: {}, expect: { d.el("data.clone.hint").exists && d.el("data.clone.signin").exists })
        d.shot("signedout")
        d.step("Sign in shows the device code", timeout: 20, act: { d.tap(d.el("data.clone.signin")) }, expect: { lab("data.clone.signin.code") == "ABCD-1234" && d.el("data.clone.signin.open").exists })
        d.shot("signin-code")
        let f = d.el("data.clone.repo")
        d.step("signed in: suggestions as I type", timeout: 45, act: { d.tap(f); d.type(f, "kit") }, expect: { d.el("data.clone.suggest.alex/kit-board").exists })
        d.shot("suggestions")
        d.step("a typed address: its destination", timeout: 15, act: { clear(f); d.type(f, repo) }, expect: { lab("data.clone.dest").contains("Documents/kit-2") })
        d.shot("dest")
        let name = d.el("data.clone.name"), go = d.app.buttons["data.clone.go"]   // the button, not the bar item around it (which is always enabled)
        d.step("a folder that holds something: refused, Clone off", timeout: 15, act: { clear(name); name.typeText("kit") }, expect: { lab("data.clone.dest.error").contains("isn't empty") && !go.isEnabled })
        d.shot("refused")
        d.step("a free name: Clone on", timeout: 15, act: { clear(name); name.typeText("kit-board") }, expect: { !d.el("data.clone.dest.error").exists && go.isEnabled && lab("data.clone.dest").contains("kit-board") })
        guard d.step("Clone: progress", timeout: 20, act: { d.tap(go) }, expect: { d.el("data.clone.cancel").exists && d.el("data.clone.job.progress").exists }) else { return }
        d.shot("progress")
        d.step("Cancel", timeout: 20, act: { d.tap(d.el("data.clone.cancel")) }, expect: { d.el("data.clone.retry").exists && lab("data.clone.job.error") == "Cancelled" })
        d.shot("cancelled")
        d.step("Try again: done, with the notes", timeout: 120, act: { d.tap(d.el("data.clone.retry")) }, expect: { d.el("data.clone.note").exists && d.el("data.clone.open").exists })
        d.notes.append("note: " + lab("data.clone.note"))
        d.shot("done-notes")
        d.step("Open thread", timeout: 20, act: { d.tap(d.el("data.clone.open")) }, expect: { d.el("thread.composer").waitForExistence(timeout: 15) })
        d.shot("thread")
        let comp = d.el("thread.composer")
        d.step("/project <address> <message>: Clone opens on it", timeout: 20, act: { d.tap(comp); d.type(comp, "/project \(repo2) hello from the clone"); d.tap(d.el("thread.send")) },
               expect: { d.el("data.clone.repo").exists && val("data.clone.repo") == repo2 && d.el("data.clone.dest").exists })
        d.shot("slash-project")
        d.step("Clone: no notes, its thread at once with the message", timeout: 60, act: { d.tap(d.el("data.clone.go")) }, expect: { d.el("thread.composer").exists && !d.el("data.clone.repo").exists && d.label("hello from the clone").exists })
        d.shot("thread2")
    }
}

extension XCUIElement {
    func tapIfThere() { if exists && isHittable { tap() } }
    func clearIfThere() { guard exists, let v = value as? String, !v.isEmpty else { return }; tap(); typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: v.count)) }
}

// A disposable data/1 hub with stand-in agents, a populated KiCad project and Gerbers.
// This journey writes a review and sends a sketch. Require an explicit test thread.
extension Journeys {
    func test_design_review() throws {
        d = Driver("design-review")
        let thread = d.env["HUB_VIEWER_THREAD"] ?? ""
        try XCTSkipIf(thread.isEmpty, "Set HUB_VIEWER_THREAD to a disposable stand-in thread")
        defer { XCUIDevice.shared.orientation = .portrait; d.finish() }
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": thread]
        d.app.launch()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"]
        if allow.waitForExistence(timeout: 2) { allow.tap() }
        let skip = d.app.buttons["Skip"]
        if skip.waitForExistence(timeout: 2) { skip.tap() }
        func see(_ id: String) -> Bool {
            d.step(id, timeout: 25, act: {}, expect: { self.d.el(id).exists })
        }
        func shot(_ name: String) { sleep(1); d.shot(name) }
        func tap(_ id: String) { d.tap(d.el(id)) }
        func more(_ tool: String) { tap("viewer.mode.more"); tap("viewer.mode." + tool) }
        guard see("data.thread.design") else { return }
        shot("thread")
        d.app.buttons["data.thread.design"].firstMatch.tap()
        guard see("data.vtab.Board") else { return }
        tap("data.vtab.Board")
        guard see("design.search") else { return }
        tap("design.fit")
        shot("board")
        tap("data.viewer.boards")
        shot("boards")
        let selected = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.pick.'")).firstMatch
        if selected.exists { selected.tap() }
        guard see("design.search") else { return }
        tap("data.viewer.layers")
        shot("layers")
        tap("data.viewer.layers")
        tap("design.search")
        guard see("design.query") else { return }
        d.el("design.query").tap()
        d.el("design.query").typeText("C101")
        tap("design.locate")
        guard see("data.viewer.info.close") else { return }
        shot("inspect")
        XCTAssertFalse(d.label("No matches").exists)
        XCTAssertTrue(d.label("C101").exists)
        d.app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'HT'")).firstMatch.tap()
        guard see("data.viewer.info.close") else { return }
        shot("net")
        XCTAssertFalse(d.label("No matches").exists)
        tap("data.viewer.info.close")
        tap("design.fit")
        tap("mgmt.tab.bom")
        guard see("mgmt.bom.filter") else { return }
        shot("bom")
        d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'mgmt.bom.row.'")).firstMatch.tap()
        guard see("mgmt.bom.row.edit") else { return }
        shot("part")
        tap("mgmt.tab.checks")
        guard see("mgmt.checks.rows") else { return }
        shot("checks")
        let finding = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'mgmt.checks.row.'")).firstMatch
        guard d.step("DRC finding", act: { self.d.tap(finding) }, expect: { self.d.el("data.viewer.info.close").exists }) else { return }
        shot("finding")
        if d.el("mgmt.close").exists { tap("mgmt.close") }
        tap("data.vtab.Schematic")
        guard see("data.viewer.sheets"), see("viewer.mode.box") else { return }
        sleep(2)
        shot("schematic")
        if d.el("data.viewer.sheets").exists {
            tap("data.viewer.sheets")
            shot("sheets")
            let child = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.pick.' AND identifier CONTAINS 'ampli_ht'")).firstMatch
            guard d.step("Child sheet", act: {}, expect: { child.exists }) else { return }
            child.tap(); sleep(2); shot("subsheet")
        }
        more("pin")
        d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.42, dy: 0.59)).tap()
        shot("sheet-markup")
        tap("design.review")
        guard see("design.label.0") else { return }
        tap("design.label.0")
        d.el("design.label.0").typeText("Verify this connection")
        tap("design.send")
        guard see("design.search") else { return }
        tap("data.vtab.Board")
        guard see("design.comment") else { return }
        tap("design.fit")
        tap("design.comment")
        guard see("data.review.composer") else { return }
        d.type(d.el("data.review.composer"), "Check clearance")
        tap("data.review.add")
        let pin = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'pin-'")).firstMatch
        guard d.step("Anchored pin", act: {}, expect: { pin.exists }) else { return }
        shot("pin")
        pin.tap()
        guard see("data.review.composer") else { return }
        d.type(d.el("data.review.composer"), "Check here too")
        tap("data.review.add")
        shot("reply")
        d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'data.review.resolve.'")).firstMatch.tap()
        shot("resolved")
        d.app.buttons["Done"].firstMatch.tap()
        func location(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
            d.app.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y))
        }
        more("pen")
        location(0.3, 0.55).press(forDuration: 0.2, thenDragTo: location(0.5, 0.46))
        tap("viewer.mode.arrow")
        location(0.7, 0.65).press(forDuration: 0.2, thenDragTo: location(0.53, 0.56))
        more("pin")
        location(0.5, 0.52).tap()
        more("polygon")
        location(0.24, 0.59).press(forDuration: 0.2, thenDragTo: location(0.4, 0.65))
        shot("markup")
        tap("design.review")
        guard see("design.send") else { return }
        shot("send")
        tap("design.send")
        guard see("design.search") else { return }
        tap("data.vtab.3D")
        sleep(4)
        shot("3d")
        XCUIDevice.shared.orientation = .landscapeLeft
        d.step("Viewer rotated to landscape", timeout: 12, act: {}, expect: {
            let window = self.d.app.windows.firstMatch.frame
            return window.width > window.height
        })
        shot("landscape")
        tap("data.vtab.Board")
        guard see("data.vtab.Gerbers") else { return }
        tap("data.vtab.Gerbers")
        guard see("data.viewer.layers") else { return }
        sleep(2)
        shot("gerbers")
        tap("data.vtab.Board")
        tap("mgmt.tab.bom")
        guard see("mgmt.bom.filter") else { return }
        shot("landscape-bom")
        tap("mgmt.close")
        XCUIDevice.shared.orientation = .portrait
        tap("data.vtab.Schematic")
        guard see("data.viewer.sheets") else { return }
        d.app.navigationBars.buttons.firstMatch.tap()
        guard see("data.thread.design") else { return }
        d.app.buttons["data.thread.design"].firstMatch.tap()
        guard see("data.viewer.sheets") else { return }
        shot("resume")
    }

    /// Real iOS app viewing Board, Schematic (with multi-sheet / multi-instance Sheets picker + child sheet navigation),
    /// and 3D against a Blood-backed hub (no regular C++ KiCad). Threads passed in HUB_VIEWER_THREAD (comma-separated).
    func test_blood_viewers() {
        d = Driver("blood-viewers"); defer { d.finish() }
        let rawThreads = (d.env["HUB_VIEWER_THREAD"] ?? "t-fcc").split(separator: ",").map(String.init).filter { !$0.isEmpty }
        let threads = rawThreads.isEmpty ? ["t-fcc"] : rawThreads
        for tid in threads {
            d.app.terminate()
            d.app.launchArguments = ["-app.alerts", "<false/>"]
            d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "viewer:" + tid, "BACKPLANE_PERFORMANCE": "1"]
            d.app.launch(); d.skipTour()
            let sb = XCUIApplication(bundleIdentifier: "com.apple.springboard")
            if sb.buttons["Allow"].waitForExistence(timeout: 3) { sb.buttons["Allow"].tap() }

            guard d.step("\(tid): Viewer opens", timeout: 45, act: {}, expect: {
                self.d.el("data.vtab.Board").exists
            }) else { d.shot("\(tid)-no-viewer"); return }
            guard d.step("\(tid): Board tab renders surface", timeout: 45, act: { self.d.tap(self.d.el("data.vtab.Board")) }, expect: {
                self.d.el("data.viewer.surface").exists && !self.d.label("No board in this project yet").exists
            }) else { d.shot("\(tid)-no-board"); return }
            if d.el("data.viewer.layers").waitForExistence(timeout: 15) {
                d.step("\(tid): Board layers menu opens", timeout: 15, act: { self.d.tap(self.d.el("data.viewer.layers")) }, expect: { self.d.el("data.layer.mode.0").exists })
                d.shot("\(tid)-board-layers")
                d.tap(d.el("data.viewer.layers"))
            }
            Thread.sleep(forTimeInterval: 1)
            d.shot("\(tid)-board")

            guard d.step("\(tid): Schematic tab renders surface + sheets", timeout: 45, act: { self.d.tap(self.d.el("data.vtab.Schematic")) }, expect: {
                self.d.el("data.viewer.surface").exists && self.d.el("data.viewer.sheets").exists
            }) else { d.shot("\(tid)-no-sch"); return }
            d.shot("\(tid)-schematic-root")

            let sheetsBtn = d.el("data.viewer.sheets")
            let rootHeader = sheetsBtn.label
            // Extract root filename (e.g. "quad_power_profiler.kicad_sch") so we pick a strictly different child sheet.
            let rootFile = rootHeader.split(whereSeparator: { $0 == " " || $0 == "," || $0 == "\n" })
                .map(String.init).first(where: { $0.hasSuffix(".kicad_sch") }) ?? ""
            let childPred = rootFile.isEmpty
                ? NSPredicate(format: "label CONTAINS '.kicad_sch'")
                : NSPredicate(format: "label CONTAINS '.kicad_sch' AND NOT (label CONTAINS %@)", rootFile)
            let childBtn = d.app.buttons.matching(childPred).firstMatch
            guard d.step("\(tid): Sheets picker lists child sheets", timeout: 20, act: { self.d.tap(sheetsBtn) }, expect: {
                childBtn.exists
            }) else { d.shot("\(tid)-no-sheets"); return }
            d.shot("\(tid)-sheets-picker")
            d.step("\(tid): Child sheet opens", timeout: 30, act: { childBtn.tap() }, expect: {
                !childBtn.exists && self.d.el("data.viewer.surface").exists && self.d.el("data.viewer.sheets").label != rootHeader
            })
            Thread.sleep(forTimeInterval: 1)
            d.shot("\(tid)-schematic-child")

            guard d.step("\(tid): 3D tab renders loaded model", timeout: 90, act: { self.d.tap(self.d.el("data.vtab.3D")) }, expect: {
                self.d.el("data.viewer.surface").exists
                    && self.d.app.buttons["Isometric view"].exists
                    && !self.d.label("No board in this project yet").exists
                    && !self.d.label("Loading 3D model\u{2026}").exists
            }) else { d.shot("\(tid)-no-3d"); return }
            Thread.sleep(forTimeInterval: 1)
            d.shot("\(tid)-3d")
        }
    }

    // The finished paragraphs of a reply being written (hub feature `paras`). Rig: scripts/mobile/ios-paras-journey.sh, whose hub and control port are
    // scripts/mobile/ios-paras.mjs (HUB_CTL): /write a reply, /posted and /writing say whether its message is there, /streamer, /kill and /start.
    func test_paras() {
        d = Driver("paras"); defer { d.finish() }
        d.app.terminate(); d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "t1"]; d.app.launch(); d.skipTour()
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow"]; if allow.waitForExistence(timeout: 4) { allow.tap() }
        func texts(_ t: String) -> XCUIElementQuery { d.app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", t)) }
        func sees(_ t: String) -> Bool { texts(t).firstMatch.exists }
        func write(_ k: String, _ n: Int, _ ms: Int) { _ = d.ctl("/write?k=\(k)&n=\(n)&ms=\(ms)") }
        func posted(_ k: String, _ t: TimeInterval = 60) -> Bool { let end = Date().addingTimeInterval(t); while Date() < end { if d.ctl("/posted?k=\(k)") { return true }; usleep(300_000) }; return false }
        func writing(_ k: String) -> Bool { d.ctl("/writing?k=\(k)") }
        func toEnd() { let b = d.el("data.thread.bottom"); if b.exists { b.tap(); sleep(1) } }
        guard d.step("the thread is open", timeout: 40, act: {}, expect: { sees("Earlier message 39.") }) else { return }

        // a reader at the end
        d.step("a paragraph shows before the reply is posted", timeout: 30, act: { write("one", 900, 80) }, expect: { sees("Reply one.") && writing("one") })
        d.step("later ones too, once each", timeout: 30, act: {}, expect: { sees("stitch the planes") && writing("one") && texts("Reply one.").count == 1 })
        d.shot("before-the-end")
        d.step("the message takes over: everything once, no unfinished row left", timeout: 40, act: { _ = posted("one") },
               expect: { texts("Reply one.").count == 1 && texts("That is all.").count == 1 && !d.el("data.para").exists })
        d.step("the end of the reply is on screen", act: {}, expect: { texts("That is all.").firstMatch.isHittable })
        d.shot("after")

        // a reader who has scrolled up
        d.app.swipeDown(); d.app.swipeDown(); sleep(2)
        let mine = d.app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Earlier message'")).allElementsBoundByIndex.first { $0.isHittable && $0.frame.minY > 200 }
        if let mine {
            let word = mine.label, at = mine.frame.minY; var most: CGFloat = 0, looks = 0
            write("two", 900, 40)
            while !d.ctl("/posted?k=two"), looks < 200 { most = max(most, abs(texts(word).firstMatch.frame.minY - at)); looks += 1 }
            sleep(1); most = max(most, abs(texts(word).firstMatch.frame.minY - at))
            d.metrics["scrolled_up_moved_pt"] = most; d.metrics["scrolled_up_looks"] = looks
            d.step("a reader who has scrolled up stays where they are", timeout: 1, act: {}, expect: { most < 1 && looks > 2 })
        } else { d.step("an earlier message on screen", timeout: 1, act: {}, expect: { false }) }

        // a reader inside the unfinished reply
        toEnd()
        d.step("a long reply is being written", timeout: 30, act: { write("three", 6000, 30) }, expect: { sees("Reply three.") })
        sleep(12); d.app.swipeDown(velocity: .slow); sleep(2)
        let line = d.app.descendants(matching: .any).matching(identifier: "data.para").staticTexts.allElementsBoundByIndex.first { $0.frame.minY > 200 && $0.frame.minY < 600 && $0.label.count > 60 }
        if let line, writing("three") {
            let word = String(line.label.prefix(60)), at = line.frame.minY
            _ = posted("three", 90); sleep(1)
            let q = d.app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", word)).allElementsBoundByIndex.map { abs($0.frame.minY - at) }.min() ?? 9999
            d.metrics["inside_moved_pt"] = q
            d.step("the line being read stays when the message takes over", timeout: 1, act: {}, expect: { q < 1 && !d.el("data.para").exists })
        } else { d.step("a line of the unfinished reply on screen", timeout: 1, act: {}, expect: { false }) }

        // left and opened again in mid reply
        toEnd()
        d.step("another reply is being written", timeout: 30, act: { write("four", 900, 150) }, expect: { sees("Reply four.") })
        func go(_ t: String) { // back to the list, then the other row
            if d.el("thread.composer").exists { d.tap(d.app.navigationBars.buttons.element(boundBy: 0)) }
            d.tap(d.app.buttons.matching(identifier: "data.section.thread.\(t)").firstMatch)
        }
        d.step("another thread shows nothing of it", timeout: 20, act: { go("t2") }, expect: { sees("Something else.") && !sees("Reply four.") })
        d.step("back in the thread, it is there again, once, before it is posted", timeout: 15, act: { go("t1") }, expect: { texts("Reply four.").count == 1 && writing("four") })
        _ = posted("four")

        // streamer mode: as in a message (looked for in the unfinished reply alone: the older replies name the file too)
        _ = d.ctl("/streamer?on=1"); sleep(1)
        let path = d.app.descendants(matching: .any).matching(identifier: "data.para").staticTexts.matching(NSPredicate(format: "label CONTAINS 'The file is'"))
        var said = ""
        d.step("streamer mode hides the person's folder in the unfinished reply", timeout: 30, act: { write("five", 900, 100) },
               expect: { if path.firstMatch.exists { said = path.firstMatch.label }; return said.contains("~/board.txt") && !sees("someone") && writing("five") })
        d.note("streamer mode, unfinished: \(said)")
        d.shot("streamer")
        d.step("and in its message", timeout: 30, act: { _ = posted("five") }, expect: { !d.el("data.para").exists && sees("~/board.txt") && !sees("someone") })
        _ = d.ctl("/streamer?on=0")

        // the hub dies in mid reply and comes back
        d.step("a reply is being written when the hub dies", timeout: 30, act: { write("six", 6000, 60) }, expect: { sees("Reply six.") })
        d.step("nothing of it stays", timeout: 15, act: { _ = d.ctl("/kill") }, expect: { !sees("Reply six.") && !d.el("data.para").exists })
        d.step("the hub is back: the next reply shows as it is written", timeout: 60, act: { _ = d.ctl("/start"); sleep(6); write("seven", 900, 150) }, expect: { texts("Reply seven.").count == 1 && writing("seven") })
        _ = posted("seven")
    }
}

/// Select text on a message, as in Messages (mobile/ios/Backplane/SelectText.swift). No hub: the app draws SELECT_MD as a conversation's two rows.
/// env (TEST_RUNNER_*): SELECT_MD=<a Markdown file>, OUT=<folder for the pictures>.
final class SelectText: XCTestCase {
    func testSelectText() throws {
        continueAfterFailure = false
        let env = ProcessInfo.processInfo.environment
        guard let md = env["SELECT_MD"], let out = env["OUT"] else { throw XCTSkip("SELECT_MD and OUT are not set") }
        let app = XCUIApplication(bundleIdentifier: env["APP_ID"] ?? "dev.backplane.gpui")
        app.launchEnvironment = ["BACKPLANE_MDPREVIEW": md, "BACKPLANE_MDPREVIEW_ROWS": "1"]
        app.launch()
        func shot(_ n: String) { try? XCUIScreen.main.screenshot().pngRepresentation.write(to: URL(fileURLWithPath: "\(out)/select-\(n).png")) }
        let words = app.textViews.firstMatch   // the only one on this screen (the row's own identifier covers the view's)
        func select(_ text: String) {
            let t = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
            XCTAssertTrue(t.waitForExistence(timeout: 15), "the message shows")
            t.press(forDuration: 1.0)
            let b = app.buttons["data.entry.select"]
            XCTAssertTrue(b.waitForExistence(timeout: 5), "the menu has Select text"); shot("menu")
            b.tap(); sleep(1); shot("pressed")
            XCTAssertTrue(words.waitForExistence(timeout: 5), "its words stand selectable")
        }
        func menu(_ name: String) -> XCUIElement { app.descendants(matching: .any).matching(NSPredicate(format: "label == %@ AND (elementType == %d OR elementType == %d)", name, XCUIElement.ElementType.menuItem.rawValue, XCUIElement.ElementType.button.rawValue)).firstMatch }

        // the reply: every block's words, in one selection, without the Markdown's marks
        select("each rail"); shot("reply")
        XCTAssertTrue(menu("Copy").waitForExistence(timeout: 5), "the system's menu comes with the selection")
        let all = words.value as? String ?? ""
        for w in ["The divider", "R1", "10k", "kicad-cli", "Check the"] { XCTAssertTrue(all.contains(w), "\(w) in \(all)") }
        for w in ["**", "```", "|", "## "] { XCTAssertFalse(all.contains(w), "\(w) in \(all)") }
        // one word of it: a double tap, then Copy; the message is back after it
        words.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 30, dy: 22)).doubleTap(); sleep(1); shot("word")
        XCTAssertTrue(words.exists, "a double tap selects a word and stays")
        // drag the end handle to the end of the line: the selection grows to "The divider" (run with SELECT_MD's heading; the caller reads the pasteboard)
        let at = words.frame, zero = app.coordinate(withNormalizedOffset: .zero)
        zero.withOffset(CGVector(dx: at.minX + 40.5, dy: at.minY + 37)).press(forDuration: 0.2, thenDragTo: zero.withOffset(CGVector(dx: at.minX + 110, dy: at.minY + 30))); sleep(1); shot("drag")
        XCTAssertTrue(menu("Copy").waitForExistence(timeout: 5), "the system's Copy")
        menu("Copy").tap()
        XCTAssertTrue(words.waitForNonExistence(timeout: 5), "Copy ends it"); shot("after-copy")

        // the person's message; a tap elsewhere puts it back
        select("Which"); sleep(1); shot("user")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.93)).tap()
        XCTAssertTrue(words.waitForNonExistence(timeout: 5), "a tap outside ends it"); shot("after-tap")
    }
}
