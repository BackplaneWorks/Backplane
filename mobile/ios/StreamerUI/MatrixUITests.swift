import XCTest

// The picture matrix: every main screen on one device, light and dark, normal and largest text, keyboard down and up. Beside each PNG stands a JSON
// of what is on the screen (type, label, frame, parent), which scripts/mobile/ios-matrix-audit.py counts. scripts/mobile/ios-matrix.sh runs it against
// the hub of scripts/mobile/ios-matrix-seed.ts. A screen that does not come is pictured as it is and named in failures.txt; the run goes on.
//   MATRIX_OUT (a folder on the Mac), MATRIX_LINK, MATRIX_DEVICE (the name in the files), MATRIX_SCREENS and MATRIX_TEXT (comma lists; default all),
//   MATRIX_FRAME=890x626 (the app drawn in a frame of that size on a 13-inch tablet: a Duo posture no command can set; no keyboard there)
#if targetEnvironment(simulator)
final class MatrixUITests: XCTestCase {
    private struct Screen { var name: String; var env: [String: String] = [:]; var ready = ""; var field = ""; var go: (@MainActor (MatrixUITests) -> Void)? }
    private let env = ProcessInfo.processInfo.environment
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
    private let draft = "Keep the connector where it is and check the lid again"
    /// One line on the narrowest screen: the chat's share is measured with this.
    private let line = "Check the lid again, please"
    private var out: URL { URL(fileURLWithPath: env["MATRIX_OUT"]!) }
    private var device: String { env["MATRIX_DEVICE"] ?? "phone" }
    private var frame: CGSize? {
        let p = (env["MATRIX_FRAME"] ?? "").split(separator: "x").compactMap { Double($0) }
        return p.count == 2 ? CGSize(width: p[0], height: p[1]) : nil
    }

    private static let screens: [Screen] = {
        func t(_ name: String, _ id: String, field: String = "", _ more: [String: String] = [:]) -> Screen {
            Screen(name: name, env: ["BACKPLANE_SELECT": id].merging(more) { $1 }, ready: "thread.composer", field: field)
        }
        func page(_ name: String, _ id: String) -> Screen { Screen(name: name, env: ["BACKPLANE_SELECT": "@" + id]) }
        func viewer(_ name: String, _ tab: String) -> Screen { Screen(name: name, env: ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": tab]) }
        func look(_ name: String, _ env: [String: String]) -> Screen { Screen(name: name, env: env) }
        return [
            Screen(name: "home"), Screen(name: "projects", env: ["BACKPLANE_TAB": "projects"]), Screen(name: "crew", env: ["BACKPLANE_TAB": "crew"]),
            Screen(name: "needs", env: ["BACKPLANE_OPEN_URL": "backplane://needs"]), page("focus", "focus"),
            Screen(name: "project", env: ["BACKPLANE_TAB": "projects"], go: { $0.tapLabel("Weather Station") }),
            Screen(name: "search", field: "data.search", go: { $0.tap("data.home.search") }),
            Screen(name: "new", field: "data.thread.new.text", go: { $0.newThread() }),
            t("thread", "rich", field: "thread.composer"), Screen(name: "scrolled", env: ["BACKPLANE_SELECT": "rich"], ready: "thread.composer", go: { $0.app.swipeDown(); usleep(900_000) }),
            t("working", "work", field: "thread.composer"), t("approval", "approve"), t("question", "ask"),
            t("plan", "plan"), t("failed", "fail"), t("empty", "empty"), t("code", "code"), t("bot", "tb1", field: "thread.composer"),
            t("picker", "rich", ["BACKPLANE_SHOW": "picker"]),
            Screen(name: "room", env: ["BACKPLANE_OPEN_URL": "backplane://room/r1"], ready: "data.room.composer", field: "data.room.composer"),
            Screen(name: "swarm", env: ["BACKPLANE_OPEN_URL": "backplane://room/s1"]),
            viewer("board", "Board"), viewer("schematic", "Schematic"), viewer("model", "3D"), viewer("files", "Files"), viewer("diff", "Diff"), viewer("review", "Review"), viewer("browser", "Browser"),
            page("settings", "settings"), page("settings-general", "settings.general"), page("settings-agents", "settings.agents"), page("settings-notifications", "settings.notifications"),
            page("accounts", "accounts"), page("mcp", "mcp"), page("hub", "hub"),
            look("settings-a", ["BACKPLANE_SELECT": "@settings", "BACKPLANE_SETTINGS_LOOK": "a"]), look("settings-b", ["BACKPLANE_SELECT": "@settings", "BACKPLANE_SETTINGS_LOOK": "b"]),
            look("settings-c", ["BACKPLANE_SELECT": "@settings", "BACKPLANE_SETTINGS_LOOK": "c"]), look("settings-search", ["BACKPLANE_SELECT": "@settings", "BACKPLANE_SETTINGS_QUERY": "sound"]),
            page("settings-machines", "settings.machines"), page("settings-about", "settings.about"), page("settings-enterprise", "settings.enterprise"), page("surfaces", "surfaces"),
            look("board-title", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "Board", "BACKPLANE_VIEWER_LOOK": "title"]), look("schematic-title", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "Schematic", "BACKPLANE_VIEWER_LOOK": "title"]), look("model-title", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "3D", "BACKPLANE_VIEWER_LOOK": "title"]),
            look("board-strip", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "Board", "BACKPLANE_VIEWER_LOOK": "strip"]), look("schematic-strip", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "Schematic", "BACKPLANE_VIEWER_LOOK": "strip"]), look("model-strip", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "3D", "BACKPLANE_VIEWER_LOOK": "strip"]),
            look("board-dock", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "Board", "BACKPLANE_VIEWER_LOOK": "dock"]), look("schematic-dock", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "Schematic", "BACKPLANE_VIEWER_LOOK": "dock"]), look("model-dock", ["BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "3D", "BACKPLANE_VIEWER_LOOK": "dock"]),
            Screen(name: "onboarding", env: ["BACKPLANE_ONBOARD_PREVIEW": "welcome"]), Screen(name: "onboarding-choice", env: ["BACKPLANE_ONBOARD_PREVIEW": "choice"]),
            Screen(name: "offline", env: ["BACKPLANE_LINK": "http://127.0.0.1:9/#token=none"]),
        ]
    }()

    override func setUp() async throws {
        guard env["MATRIX_OUT"] != nil, env["MATRIX_LINK"] != nil else { throw XCTSkip("Requires MATRIX_OUT and MATRIX_LINK") }
        continueAfterFailure = true
    }

    // MARK: getting there
    /// The moment before the launch itself: ending the app that ran before is not part of it.
    @MainActor @discardableResult private func start(_ s: Screen, text: String = "normal", look: String = "light") -> TimeInterval {
        app.terminate()
        app.launchEnvironment = ["BACKPLANE_LINK": env["MATRIX_LINK"]!, "BACKPLANE_LINK_KEEP": "1"].merging(s.env) { $1 }
        for pair in (env["MATRIX_ENV"] ?? "").split(separator: ";") { let p = pair.split(separator: "=", maxSplits: 1).map(String.init); if p.count == 2 { app.launchEnvironment[p[0]] = p[1] } }
        if let f = env["MATRIX_FRAME"], !f.isEmpty { app.launchEnvironment["BACKPLANE_DUO_FRAME"] = f }
        if let d = env["MATRIX_DUO"], !d.isEmpty { app.launchEnvironment["BACKPLANE_DUO"] = d }
        app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999", "-data.drafts", "{}", "-app.appearance", look]
            + (text == "xxxl" ? ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"] : [])
        let t = ProcessInfo.processInfo.systemUptime
        app.launch()
        return t
    }
    /// On the screen, between the title and the composer: a message below the edge of the list exists too.
    @MainActor private func seen(_ e: XCUIElement, within s: TimeInterval) -> Bool {
        let end = ProcessInfo.processInfo.systemUptime + s, box = by("thread.composer")
        repeat {
            if e.exists, box.exists { let r = e.frame; if r.height > 0, r.maxY > 60, r.minY < box.frame.minY, e.isHittable { return true } }
            usleep(50_000)
        } while ProcessInfo.processInfo.systemUptime < end
        return false
    }
    @MainActor private func by(_ id: String) -> XCUIElement { app.descendants(matching: .any).matching(identifier: id).firstMatch }
    @MainActor fileprivate func tap(_ id: String) { let e = by(id); if e.waitForExistence(timeout: 12) { e.tap() } else { note("no \(id)") } }
    @MainActor fileprivate func tapLabel(_ label: String) {
        let e = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", label)).firstMatch
        for _ in 0..<5 where e.waitForExistence(timeout: 6) && !e.isHittable { app.swipeUp(); usleep(400_000) }
        if e.exists && e.isHittable { e.tap() } else { note("no \(label)") }
    }
    @MainActor fileprivate func newThread() {
        tap("data.new")
        let item = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'New thread'")).firstMatch
        if !by("data.thread.new.text").waitForExistence(timeout: 2), item.waitForExistence(timeout: 3) { item.tap() }
        if !by("data.thread.new.text").waitForExistence(timeout: 4) { let p = app.buttons["Weather Station"].firstMatch; if p.exists { p.tap() } }
    }
    private var at = ""
    private func note(_ what: String) {
        let f = out.appendingPathComponent("failures.txt"), line = Data("\(at): \(what)\n".utf8)
        if let h = try? FileHandle(forWritingTo: f) { _ = try? h.seekToEnd(); try? h.write(contentsOf: line); try? h.close() } else { try? line.write(to: f) }
    }

    // MARK: what is there
    private static let types: [XCUIElement.ElementType: String] = [.other: "Other", .application: "Application", .window: "Window", .sheet: "Sheet", .alert: "Alert", .button: "Button", .navigationBar: "NavigationBar",
        .tabBar: "TabBar", .toolbar: "Toolbar", .table: "Table", .cell: "Cell", .collectionView: "CollectionView", .slider: "Slider", .switch: "Switch", .toggle: "Toggle", .link: "Link", .image: "Image", .icon: "Icon",
        .searchField: "SearchField", .scrollView: "ScrollView", .scrollBar: "ScrollBar", .staticText: "StaticText", .textField: "TextField", .secureTextField: "SecureTextField", .textView: "TextView", .menu: "Menu",
        .menuItem: "MenuItem", .menuButton: "MenuButton", .popUpButton: "PopUpButton", .segmentedControl: "SegmentedControl", .picker: "Picker", .progressIndicator: "ProgressIndicator", .activityIndicator: "ActivityIndicator",
        .tab: "Tab", .webView: "WebView", .keyboard: "Keyboard", .key: "Key", .stepper: "Stepper", .popover: "Popover"]
    /// The PNG and its JSON. In a frame both are cut to it, so every picture starts at the app's own corner.
    @MainActor private func take(_ s: Screen, _ look: String, _ text: String, keys: Bool) {
        let name = "\(s.name)-\(device)-\(look)" + (text == "xxxl" ? "-xxxl" : "") + (keys ? "-kb" : "")
        var image = XCUIScreen.main.screenshot().image
        let origin = frame == nil ? CGPoint.zero : CGPoint(x: 40, y: 40)
        guard let root = try? app.snapshot() else { note("no snapshot"); return }
        let size = frame ?? root.frame.size
        if frame != nil {
            let f = UIGraphicsImageRendererFormat(); f.scale = image.scale
            let whole = image
            image = UIGraphicsImageRenderer(size: size, format: f).image { _ in whole.draw(at: CGPoint(x: -origin.x, y: -origin.y)) }
        }
        var items: [[String: Any]] = [], keyboard: CGRect?, bar = CGFloat.greatestFiniteMagnitude
        func walk(_ e: XCUIElementSnapshot, _ parent: Int) {
            let r = e.frame.offsetBy(dx: -origin.x, dy: -origin.y)
            if e.elementType == .keyboard {   // one may be reported below the screen while none shows
                let seen = r.intersection(CGRect(origin: .zero, size: size))
                if seen.height > 120 { keyboard = keyboard.map { $0.union(r) } ?? r }
                return
            }
            // the bar of suggestions is not part of the keyboard's own element: the file keeps the keyboard as reported, and the audit takes the bar off
            if ["inputView", "SystemInputAssistantView"].contains(e.identifier), r.width > 200, r.minY > 100, r.minY < size.height - 120 { bar = min(bar, r.minY) }
            guard r.width.isFinite, r.height.isFinite, r.minX.isFinite, r.minY.isFinite else { return }
            var o: [String: Any] = ["type": Self.types[e.elementType] ?? "Type\(e.elementType.rawValue)", "label": e.label, "id": e.identifier, "value": e.value.map { "\($0)" } ?? "",
                                    "x": r.minX, "y": r.minY, "w": r.width, "h": r.height, "enabled": e.isEnabled, "selected": e.isSelected]
            if parent >= 0 { o["parent"] = parent }
            items.append(o); let me = items.count - 1
            e.children.forEach { walk($0, me) }
        }
        walk(root, -1)
        // the snapshot has no hit test: an element counts as hittable when its middle is on the screen and over the keyboard
        let floor = keyboard.map { min($0.minY, bar) } ?? size.height
        for i in items.indices {
            let x = (items[i]["x"] as! CGFloat) + (items[i]["w"] as! CGFloat) / 2, y = (items[i]["y"] as! CGFloat) + (items[i]["h"] as! CGFloat) / 2
            items[i]["hittable"] = x >= 0 && x <= size.width && y >= 0 && y <= floor
        }
        let doc: [String: Any] = ["screen": s.name, "device": device, "appearance": look, "text": text, "window": ["w": size.width, "h": size.height], "elements": items,
                                  "keyboard": keyboard.map { ["x": $0.minX, "y": $0.minY, "w": $0.width, "h": $0.height] as Any } ?? NSNull()]
        do {
            try image.pngData()!.write(to: out.appendingPathComponent(name + ".png"))
            try JSONSerialization.data(withJSONObject: doc, options: [.sortedKeys]).write(to: out.appendingPathComponent(name + ".json"))
        } catch { note("\(error)") }
        if keys && keyboard == nil { note("the keyboard did not come") }
    }
    /// Nothing still loads and the made-up agent lives; else the picture is named in failures.txt and not for judging.
    @MainActor private func settled() {
        let end = ProcessInfo.processInfo.systemUptime + 25
        while by("data.viewer.loading").exists, ProcessInfo.processInfo.systemUptime < end { usleep(300_000) }
        if by("data.viewer.loading").exists { note("still loading") }
        if app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'was killed'")).firstMatch.exists { note("the made-up agent was killed") }
    }

    @MainActor func testMatrix() {
        let only = Set((env["MATRIX_SCREENS"] ?? "").split(separator: ",").map(String.init))
        for text in (env["MATRIX_TEXT"] ?? "normal,xxxl").split(separator: ",").map(String.init) {
            for s in Self.screens where only.isEmpty || only.contains(s.name) {
                for look in ["light", "dark"] {
                    at = "\(s.name)-\(device)-\(look)-\(text)"
                    XCUIDevice.shared.appearance = look == "dark" ? .dark : .light
                    start(s, text: text, look: look)
                    _ = app.wait(for: .runningForeground, timeout: 15)
                    if !s.ready.isEmpty, !by(s.ready).waitForExistence(timeout: 20) { note("no \(s.ready)") } else if s.ready.isEmpty { sleep(3) }
                    settled()
                    s.go?(self)
                    sleep(["board", "schematic", "model"].contains(where: { s.name.hasPrefix($0) }) ? 7 : 2)
                    take(s, look, text, keys: false)
                    guard !s.field.isEmpty, frame == nil else { continue }
                    let field = by(s.field)
                    guard field.waitForExistence(timeout: 6) else { note("no \(s.field)"); continue }
                    if !field.isHittable { note("\(s.field) is out of reach") }
                    field.tap(); usleep(900_000)
                    app.typeText(s.name == "search" ? "connector" : line)
                    sleep(1)
                    take(s, look, text, keys: true)
                }
            }
        }
    }

    /// Launch, a thread opened from Home, typing, and a scroll through 400 messages. Each three times; times hold XCTest's own share, so only compare like with like.
    @MainActor func testSpeed() {
        let f = out.appendingPathComponent("timing-\(device).jsonl"), up = { ProcessInfo.processInfo.systemUptime }
        XCUIDevice.shared.appearance = .light
        for _ in 0..<3 {
            at = "speed"
            var t = start(Screen(name: "home"))
            let row = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Check the connector clearance around'")).firstMatch
            let home = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS 'Export the production files'")).firstMatch
            MatrixTiming.record("launch_to_ready", since: t, file: f, sample: device, succeeded: home.waitForExistence(timeout: 20))
            for _ in 0..<6 where !(row.exists && row.isHittable) { app.swipeUp(); usleep(300_000) }
            if row.exists && row.isHittable {
                t = up(); row.tap()
                let last = app.staticTexts.matching(NSPredicate(format: "label CONTAINS 'Do you want me to move the connector now'")).firstMatch
                MatrixTiming.record("open", since: t, file: f, sample: device, succeeded: seen(last, within: 20))
            } else { note("the thread's row was not found on Home") }
            start(Screen(name: "thread", env: ["BACKPLANE_SELECT": "rich"]))
            let box = by("thread.composer")
            guard box.waitForExistence(timeout: 20) else { note("no composer"); continue }
            box.tap(); _ = app.keyboards.firstMatch.waitForExistence(timeout: 5); sleep(1)
            t = up(); app.typeText(draft)
            MatrixTiming.record("typing", since: t, file: f, sample: device, succeeded: (box.value as? String) == draft)
        }
        start(Screen(name: "long", env: ["BACKPLANE_SELECT": "long"]))
        _ = by("thread.composer").waitForExistence(timeout: 20); sleep(3)
        // the transcript is the tallest list on the screen
        let panes = app.scrollViews.allElementsBoundByIndex.filter(\.exists)
        guard let list = panes.max(by: { $0.frame.height * $0.frame.width < $1.frame.height * $1.frame.width }) else { note("no transcript"); return }
        matrixScroll(list)
    }
}
#endif
