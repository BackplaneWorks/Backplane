import XCTest

#if targetEnvironment(simulator)
/// PICK=1 adds these two checks without changing the ordinary Diff picture.
final class MatrixDiffPickUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment
    private let app = XCUIApplication(bundleIdentifier: "dev.backplane.gpui")
    private let prefix = "data.diff.line."

    @MainActor func testNormal() throws { try check(large: false) }
    @MainActor func testLargest() throws { try check(large: true) }

    @MainActor private func check(large: Bool) throws {
        guard env["MATRIX_DEVICE"] == "duo-folded", let link = env["MATRIX_LINK"],
              let directory = env["MATRIX_OUT"] else { throw XCTSkip("Requires the folded Duo matrix hub") }
        continueAfterFailure = false
        app.terminate()
        app.launchEnvironment = ["BACKPLANE_LINK": link, "BACKPLANE_LINK_KEEP": "1",
                                 "BACKPLANE_SELECT": "viewer:rich", "BACKPLANE_VTAB": "Diff"]
        for pair in (env["MATRIX_ENV"] ?? "").split(separator: ";") {
            let parts = pair.split(separator: "=", maxSplits: 1).map(String.init)
            if parts.count == 2 { app.launchEnvironment[parts[0]] = parts[1] }
        }
        app.launchArguments = ["-BackplaneLang", "en", "-AppleLanguages", "(en)", "-alerts.later.at", "9999999999",
                               "-app.appearance", "light", "-bp.diff.mode", "unified"]
        if large { app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"] }
        app.launch()
        defer { app.terminate() }
        let unstaged = app.buttons["data.diff.scope.unstaged"]
        XCTAssertTrue(unstaged.waitForExistence(timeout: 30), "No Diff scopes")
        unstaged.tap()
        let lines = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", prefix))
        XCTAssertTrue(lines.firstMatch.waitForExistence(timeout: 20), "No unstaged diff in the seeded project")
        // The first file has consecutive numbered lines. Select the middle of three
        // rows so neither arrow is disabled, even at the start of a hunk.
        let initial = lines.allElementsBoundByIndex
        let ids = initial.map { $0.identifier }
        let index = try XCTUnwrap(ids.indices.first { i in
            guard i > 0, i + 1 < ids.count else { return false }
            let pieces = ids[i].split(separator: ".")
            guard pieces.count == 5, let row = Int(pieces[4]) else { return false }
            let base = prefix + String(pieces[3]) + "."
            return ids[i - 1] == base + String(row - 1) && ids[i + 1] == base + String(row + 1)
        }, "Need three consecutive unified diff rows")
        let chosen = app.buttons[ids[index]]
        chosen.tap()
        let place = app.descendants(matching: .any).matching(identifier: "data.diff.sel.place").firstMatch
        XCTAssertTrue(place.waitForExistence(timeout: 5), "Selecting a line did not show the picked bar")
        let up = app.buttons["data.diff.sel.up"], down = app.buttons["data.diff.sel.down"]
        guard up.waitForExistence(timeout: 3) else {
            throw XCTSkip("data.diff.sel.up absent on this build (baseline). Line adjustment is unverified.")
        }
        XCTAssertTrue(down.exists)
        try save(URL(fileURLWithPath: directory), large: large)
        for button in [up, down] {
            XCTAssertGreaterThanOrEqual(button.frame.width, 44)
            XCTAssertGreaterThanOrEqual(button.frame.height, 44)
            XCTAssertTrue(button.isEnabled && button.isHittable)
        }
        @MainActor func verify(_ i: Int) -> String {
            let line = app.buttons[ids[i]]
            let selected = lines.allElementsBoundByIndex.filter { $0.isSelected }
            XCTAssertEqual(selected.map { $0.identifier }, [ids[i]], "Only the picked line should be selected")
            XCTAssertGreaterThanOrEqual(line.frame.width, 44)
            let location = place.label
            let number = String(location.split(separator: ":").last ?? "").replacingOccurrences(of: " (old)", with: "")
            XCTAssertNotNil(Int(number), "Expected file:line in the picked bar")
            XCTAssertEqual(line.label, "Line " + number)
            return location
        }
        let start = verify(index)
        down.tap()
        XCTAssertNotEqual(verify(index + 1), start)
        up.tap()
        XCTAssertEqual(verify(index), start)
    }

    @MainActor private func save(_ directory: URL, large: Bool) throws {
        let stem = "diff-picked-duo-folded-light" + (large ? "-xxxl" : "")
        let shot = XCUIScreen.main.screenshot()
        let root = try app.snapshot()
        let size = root.frame.size
        let types: [XCUIElement.ElementType: String] = [.button: "Button", .staticText: "StaticText",
            .scrollView: "ScrollView", .table: "Table", .collectionView: "CollectionView", .link: "Link"]
        var items = [[String: Any]]()
        func walk(_ node: XCUIElementSnapshot, parent: Int) {
            let r = node.frame
            guard r.minX.isFinite, r.minY.isFinite, r.width.isFinite, r.height.isFinite else { return }
            let index = items.count
            items.append(["type": types[node.elementType] ?? "Other", "id": node.identifier,
                          "label": node.label, "value": node.value.map { String(describing: $0) } ?? "",
                          "selected": node.isSelected, "enabled": node.isEnabled, "parent": parent,
                          "hittable": root.frame.contains(CGPoint(x: r.midX, y: r.midY)),
                          "x": r.minX, "y": r.minY, "w": r.width, "h": r.height])
            for child in node.children { walk(child, parent: index) }
        }
        walk(root, parent: -1)
        let doc: [String: Any] = ["screen": "diff-picked", "device": "duo-folded", "appearance": "light",
                                  "text": large ? "xxxl" : "normal", "keyboard": NSNull(),
                                  "window": ["w": size.width, "h": size.height], "elements": items]
        try shot.pngRepresentation.write(to: directory.appendingPathComponent(stem + ".png"))
        try JSONSerialization.data(withJSONObject: doc, options: [.sortedKeys])
            .write(to: directory.appendingPathComponent(stem + ".json"))
    }
}
#endif
