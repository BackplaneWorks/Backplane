import XCTest

// `$skill` pills on the iOS simulator (feature `skillrefs`, docs/PHONE-DATA.md, Skill pills), through real taps and typing, against a private hub whose
// project has the skill `pdf-tools` (skill-hub.mjs, run by skill-pills.sh). Thread t5 holds a message naming `$pdf-tools` (the agent loads it),
// `$house-notes` (read from its file), `$made-up-skill` (no skill) and `$HOME` (no word of the hub's). What a pill is cannot be read from the text
// view's value, which stays the text as written; it is read from what the keyboard does to it: one Backspace after a pill takes the whole word.
// The pictures (sent-light, card-*, composer-light, selected, dark, composer-dark, landscape) are for a person's eye.
final class SkillPillRows: XCTestCase {
    var d: Driver!
    override func setUp() { continueAfterFailure = true }

    func test_skill_pills() {
        d = Driver("skill-pills"); defer { d.finish() }
        d.app.terminate()
        d.app.launchArguments = ["-app.alerts", "<false/>"]
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "t5"]
        d.app.launch()
        let composer = d.el("thread.composer")
        _ = composer.waitForExistence(timeout: 40)
        func draft() -> String { (composer.value as? String) ?? "" }
        func back(_ n: Int = 1) { composer.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: n)) }
        func clear() { let n = draft().count; if n > 0 { back(n + 2) } }

        // a sent message: every word the hub gave a ref for is a pill, said as "Skill name"; $HOME stays text
        let said = "Skill pdf-tools first, then Skill made-up-skill and Skill house-notes for the notes. $HOME stays as it is, and Skill pdf-tools again."
        let msg = d.label("Skill pdf-tools first")
        d.step("the message's skill words are pills", timeout: 40, act: {}, expect: { msg.exists && msg.label == said })
        if msg.exists && msg.label != said { d.note("the message says: \(msg.label)") }
        d.shot("sent-light")

        // a tap on a pill: its card, with how the agent has the skill and its description
        let card = d.el("data.skill.card")
        d.step("a tap on a known pill shows its card", timeout: 10, act: { msg.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 34, dy: 10)).tap() },
               expect: { card.exists && card.label.contains("pdf-tools") && card.label.contains("The agent loads this skill itself") && card.label.contains("Read, split, merge and fill PDF files.") })
        d.shot("card-known")
        d.step("a tap elsewhere closes it", timeout: 10, act: { d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap() }, expect: { !card.exists })
        // the other pills are found by tapping along the message's lines (where they wrap depends on the screen)
        var seen: [String] = []
        for y in stride(from: CGFloat(10), to: msg.frame.height, by: 21) {
            for x in stride(from: CGFloat(20), to: msg.frame.width - 6, by: 36) {
                if seen.count == 2 { break }
                msg.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y)).tap()
                guard card.waitForExistence(timeout: 0.8) else { continue }
                let l = card.label
                for (name, line) in [("made-up-skill", "No such skill here"), ("house-notes", "The agent reads this skill from its file")] where l.contains(name) && l.contains(line) && !seen.contains(name) {
                    seen.append(name); d.shot("card-" + name)
                }
                d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
                _ = card.waitForNonExistence(timeout: 3)
            }
        }
        d.step("the missing skill's card says so, the other agents' skill's that it is read from its file", timeout: 1, act: {}, expect: { seen.sorted() == ["house-notes", "made-up-skill"] })
        // long-press: the message's own menu still comes (the pills' view takes only the taps on a pill)
        d.step("a long-press still offers the message's menu", timeout: 10, act: { msg.press(forDuration: 1.2) }, expect: { d.app.buttons["Copy"].exists })
        d.shot("menu")
        d.tap(d.app.buttons["Copy"])

        // the composer: a word being typed is text; once ended (and the hub has answered) it is a pill, and Backspace takes it whole
        d.tap(composer)
        d.type(composer, "use $pdf-tools")
        if d.app.buttons["Continue"].waitForExistence(timeout: 2) { d.app.buttons["Continue"].tap() }
        sleep(2)
        d.step("Backspace in the word being typed takes one letter", timeout: 5, act: { back() }, expect: { draft() == "use $pdf-tool" })
        d.type(composer, "s and ")
        sleep(2)   // the space ended the word: mentions.resolve is asked (150 ms after the last change) and its answer styles it
        d.step("the text is kept as written", timeout: 5, act: {}, expect: { draft() == "use $pdf-tools and " })
        d.type(composer, "$made-up-skill, $HOME then $pdf-to")
        sleep(2)
        d.shot("composer-light")
        d.step("Backspace in the last word takes one letter", timeout: 5, act: { back() }, expect: { draft() == "use $pdf-tools and $made-up-skill, $HOME then $pdf-t" })
        d.step("back to the word that is no skill: its letters go one by one", timeout: 5, act: { back(13) }, expect: { draft() == "use $pdf-tools and $made-up-skill, $HOM" })
        d.step("and on to the missing skill's word: the comma after it goes, the pill stays", timeout: 5, act: { back(6) }, expect: { draft() == "use $pdf-tools and $made-up-skill" })
        d.step("Backspace after the missing skill's pill takes the whole pill", timeout: 5, act: { back() }, expect: { draft() == "use $pdf-tools and " })
        d.step("the space and the word before it go letter by letter", timeout: 5, act: { back(5) }, expect: { draft() == "use $pdf-tools" })
        d.step("Backspace after the known pill takes the whole pill", timeout: 5, act: { back() }, expect: { draft() == "use " })
        d.step("typing goes on as text", timeout: 5, act: { d.type(composer, "it") }, expect: { draft() == "use it" })
        clear()

        // a pick from the mention bar is a pill at once, the caret after it
        d.type(composer, "$pdf")
        let pick = d.app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "$pdf-tools")).firstMatch
        d.step("the bar offers the skill", timeout: 15, act: {}, expect: { pick.exists })
        d.step("a pick puts the word in the draft", timeout: 10, act: { d.tap(pick) }, expect: { draft() == "$pdf-tools " })
        d.step("the caret is after it: typing goes on there", timeout: 5, act: { d.type(composer, "x") }, expect: { draft() == "$pdf-tools x" })
        d.step("Backspace twice is back at the pill's end", timeout: 5, act: { back(2) }, expect: { draft() == "$pdf-tools" })
        d.step("a letter typed at the pill's end makes it text again: Backspace then takes one letter", timeout: 5, act: { d.type(composer, "y"); back(2) }, expect: { draft() == "$pdf-tool" })
        clear()

        // a tap inside a pill puts the caret at an edge, never in it
        d.type(composer, "ab $pdf-tools cd")
        sleep(2)
        d.step("a tap in the pill leaves the caret at one of its edges", timeout: 8, act: {
            composer.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 70, dy: 12)).tap(); sleep(1); composer.typeText("Z")
        }, expect: { ["ab Z$pdf-tools cd", "ab $pdf-toolsZ cd"].contains(draft()) })
        if !["ab Z$pdf-tools cd", "ab $pdf-toolsZ cd"].contains(draft()) { d.note("after the tap and Z: \(draft())") }
        composer.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0)).withOffset(CGVector(dx: -8, dy: 12)).tap(); sleep(1)   // the caret to the line's end
        clear()
        d.step("the box is empty again", timeout: 5, act: {}, expect: { draft().isEmpty || draft() == "Message" })

        // a pasted word is a pill at once (the word is known from before): one Backspace takes it
        UIPasteboard.general.string = "$pdf-tools"
        composer.press(forDuration: 1.2)
        let paste = d.app.menuItems["Paste"].exists ? d.app.menuItems["Paste"] : d.app.buttons["Paste"]
        if !paste.waitForExistence(timeout: 4) { composer.tap(); sleep(1); composer.tap() }
        d.step("Paste puts the word in the box", timeout: 10, act: { d.tap(paste) }, expect: { draft() == "$pdf-tools" })
        sleep(1)
        d.step("a pasted word is a pill at once: Backspace takes it whole", timeout: 5, act: { back() }, expect: { draft().isEmpty || draft() == "Message" })
        clear()

        // what is typed right after a pill, and after a pill was deleted, is plain text (not in the pill's colour or spacing): a picture
        d.type(composer, "$made-up-skill ")
        sleep(2)
        back(2)                       // the space, then the pill: the box is empty, the last thing in it was a pill
        d.type(composer, "plain $made-up-skill ")
        sleep(2)
        back()                        // the caret right after the pill
        d.type(composer, "!then")
        sleep(1)
        d.step("typed after a pill and after a deleted pill", timeout: 5, act: {}, expect: { draft() == "plain $made-up-skill!then" })
        d.shot("typed-after")
        clear()

        // a selection takes a pill whole: a double tap in it selects all of it, and what is typed replaces all of it
        d.type(composer, "ab $pdf-tools cd")
        sleep(2)
        d.step("a double tap in a pill selects the whole pill", timeout: 8, act: {
            composer.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 70, dy: 12)).doubleTap(); sleep(1); d.shot("selected"); composer.typeText("X")
        }, expect: { draft() == "ab X cd" })
        if draft() != "ab X cd" { d.note("after the double tap and X: \(draft())") }
        composer.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0)).withOffset(CGVector(dx: -8, dy: 12)).tap(); sleep(1)
        clear()

        // sent: the message shows its pills at once (the composer hands what it knows to the message it sends), then as the hub has them
        d.type(composer, "use $pdf-tools and $made-up-skill then $pdf-to")
        sleep(2)
        d.step("the draft goes as written", timeout: 30, act: { back(13); d.type(composer, " zqshort"); d.tap(d.el("thread.send")) },
               expect: { d.label("use Skill pdf-tools and Skill made-up-skill zqshort").exists })
        // a draft left in the box is back after a relaunch; a first tap in the box puts the caret where a draft without pills gets it too
        // (asked both ways: where the letter typed after the tap lands is noted, and it must not land inside a pill)
        d.type(composer, "next house notes, made up skill and more")
        sleep(1)
        d.app.terminate(); d.app.launch()
        _ = composer.waitForExistence(timeout: 40)
        d.step("a plain draft is back", timeout: 20, act: {}, expect: { draft() == "next house notes, made up skill and more" })
        sleep(2)
        d.tap(composer); sleep(1); composer.typeText("Q")
        d.note("a plain draft after a relaunch, a tap in the box and Q: \(draft())")
        // (emptied through the hub: a send)
        d.step("the plain draft goes", timeout: 30, act: { d.type(composer, " zqshort"); d.tap(d.el("thread.send")) }, expect: { draft().isEmpty || draft() == "Message" })
        d.type(composer, "next $house-notes, $made-up-skill and $pdf-to")
        sleep(2)
        d.app.terminate()
        d.app.launchArguments = ["-app.alerts", "<false/>", "-app.appearance", "dark", "-app.textSize", "xxl"]   // and the app's larger text
        d.app.launch()
        _ = composer.waitForExistence(timeout: 40)
        d.step("the draft with skill words is back", timeout: 20, act: {}, expect: { draft() == "next $house-notes, $made-up-skill and $pdf-to" })
        sleep(3)
        d.shot("dark")
        d.tap(composer); sleep(2)
        d.shot("composer-dark")
        let pillDrafts = ["Qnext $house-notes, $made-up-skill and $pdf-to", "next Q$house-notes, $made-up-skill and $pdf-to", "next $house-notesQ, $made-up-skill and $pdf-to",
                          "next $house-notes, Q$made-up-skill and $pdf-to", "next $house-notes, $made-up-skillQ and $pdf-to", "next $house-notes, $made-up-skill and Q$pdf-to",
                          "next $house-notes, $made-up-skill and $pdf-toQ", "next $house-notes,Q $made-up-skill and $pdf-to", "next $house-notes, $made-up-skill Qand $pdf-to",
                          "next $house-notes, $made-up-skill andQ $pdf-to", "nextQ $house-notes, $made-up-skill and $pdf-to"]
        d.step("a letter typed after a tap in the box never lands inside a pill", timeout: 5, act: { composer.typeText("Q") }, expect: { pillDrafts.contains(draft()) })
        d.note("the draft with pills after a relaunch, a tap in the box and Q: \(draft())")
        // turned: the pills wrap with the wider lines
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(3)
        d.shot("landscape")
        XCUIDevice.shared.orientation = .portrait
        sleep(2)
        d.shot("portrait-again")
    }
}
