import XCTest

// Reference pills on the iOS simulator (feature `skillrefs`, docs/PHONE-DATA.md, Pills), through real taps and typing, against a private hub whose
// project has the skill `pdf-tools` (skill-hub.mjs, run by skill-pills.sh). Thread t5 holds a message naming `$pdf-tools` (the agent loads it),
// `$house-notes` (read from its file), `$made-up-skill` (no skill) and `$HOME` (no word of the hub's), and one naming a thread (`>fix-the-lag`), the
// project (`%rocket-lab`), a bot (`@pip`), a room (`#bringup`), a model (`&claude/opus`) and `@ghost` (nothing). What a pill is cannot be read from the
// text view's value, which stays the text as written; it is read from what the keyboard does to it: one Backspace after a pill takes the whole word.
// The pictures (sent-light, card-*, opened-*, composer-light, composer-kinds-light, selected, dark, composer-dark, composer-kinds-dark,
// sent-kinds-dark, landscape) are for a person's eye.
final class SkillPillRows: XCTestCase {
    var d: Driver!
    override func setUp() { continueAfterFailure = true }

    func test_sigil_hints() {
        d = Driver("skill-hints"); defer { d.finish() }
        d.app.launchEnvironment = ["BACKPLANE_LINK": d.link, "BACKPLANE_SELECT": "t5"]
        d.app.launch()
        let field = d.el("thread.composer")
        XCTAssertTrue(field.waitForExistence(timeout: 40))
        field.tap()
        field.typeText("$")
        let skill = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "data.mention.$")).firstMatch
        XCTAssertTrue(skill.waitForExistence(timeout: 15))
        d.shot("bare")
        let word = String(skill.identifier.dropFirst("data.mention.".count))
        skill.tap()
        XCTAssertEqual(field.value as? String, word + " ")
        field.typeText("and $")
        XCTAssertTrue(skill.waitForExistence(timeout: 10))
        d.shot("subsequent")
        field.typeText(XCUIKeyboardKey.escape.rawValue)
        XCTAssertTrue(skill.waitForNonExistence(timeout: 5))
        d.shot("dismiss")
        field.typeText(" %")
        let project = d.app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "data.mention.%")).firstMatch
        XCTAssertTrue(project.waitForExistence(timeout: 10))
        d.shot("reopen")
    }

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
        // the other sigils: a thread, a project, a bot, a room and a model are pills too, each said as its kind and name; @ghost names nothing and stays text
        let msg2 = d.label("See Thread Fix the lag")
        func saidKinds(_ l: String) -> Bool {
            l.hasPrefix("See Thread Fix the lag in Project Rocket lab, ask Bot Pip in Room bringup with Model ") && l.hasSuffix(", not @ghost. Use Skill pdf-tools.") && !l.contains("&claude")
        }
        d.step("the other sigils' words are pills, each said as its kind and name", timeout: 20, act: {}, expect: { msg2.exists && saidKinds(msg2.label) })
        if msg2.exists && !saidKinds(msg2.label) { d.note("the second message says: \(msg2.label)") }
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

        // the other kinds' cards: the name, what it is and the hub's line; Open for a thread, a project, a bot and a room, none for a model
        let open = d.el("data.pill.open")
        var at: [String: CGVector] = [:], opens: [String: Bool] = [:], says: [String: String] = [:]
        for y in stride(from: CGFloat(10), to: msg2.frame.height, by: 21) {
            for x in stride(from: CGFloat(20), to: msg2.frame.width - 6, by: 30) {
                if at.count == 5 { break }
                msg2.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y)).tap()
                guard card.waitForExistence(timeout: 0.8) else { continue }
                let l = card.label
                if let kind = ["thread", "project", "bot", "room", "model"].first(where: { l.contains(", " + $0) }), at[kind] == nil {
                    at[kind] = CGVector(dx: x, dy: y); opens[kind] = open.exists; says[kind] = l; d.shot("card-" + kind)
                }
                d.app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
                _ = card.waitForNonExistence(timeout: 3)
            }
        }
        d.step("every other kind's pill has a card", timeout: 1, act: {}, expect: { at.keys.sorted() == ["bot", "model", "project", "room", "thread"] })
        d.step("the cards say the name, the kind and the hub's line", timeout: 1, act: {}, expect: {
            (says["thread"] ?? "").hasPrefix("Fix the lag, thread") && (says["thread"] ?? "").contains("Rocket lab") && (says["project"] ?? "").hasPrefix("Rocket lab, project")
                && (says["bot"] ?? "").hasPrefix("Pip, bot") && (says["room"] ?? "").hasPrefix("bringup, room") && (says["model"] ?? "").contains(", model")
        })
        d.step("Open is on the thread's, the project's, the bot's and the room's card, not on the model's", timeout: 1, act: {}, expect: {
            opens["thread"] == true && opens["project"] == true && opens["bot"] == true && opens["room"] == true && opens["model"] == false
        })
        d.note("cards: \(says.sorted { $0.key < $1.key }.map { "\($0.key): \($0.value)" }.joined(separator: " | "))")
        // Open goes where the word points, as a link to it does; Back is this thread again
        func openCard(_ kind: String) {
            guard let v = at[kind] else { return }
            msg2.coordinate(withNormalizedOffset: .zero).withOffset(v).tap()
            if open.waitForExistence(timeout: 4) { open.tap() }
        }
        func backHere() { d.tap(d.app.navigationBars.buttons.element(boundBy: 0)); _ = composer.waitForExistence(timeout: 8); sleep(1) }
        d.step("Open on the thread's card lands in that thread", timeout: 15, act: { openCard("thread") }, expect: { d.label("zqlag the list scrolls slowly").exists && !card.exists })
        sleep(1)
        d.shot("opened-thread")
        backHere()
        d.step("Back is the thread the pill was in", timeout: 10, act: {}, expect: { msg2.exists })
        d.step("Open on the bot's card lands in its chat", timeout: 15, act: { openCard("bot") }, expect: { d.label("zqpip here").exists })
        sleep(1)
        d.shot("opened-bot")
        backHere()
        d.step("Open on the room's card lands in the room", timeout: 15, act: { openCard("room") }, expect: { d.label("zqroom is open").exists })
        sleep(1)
        d.shot("opened-room")
        backHere()
        // (a project opens as its link does: its page over the list, the thread left; the app is started on the thread again after it)
        d.step("Open on the project's card lands on the project's page", timeout: 15, act: { openCard("project") }, expect: { !composer.exists && d.el("data.project.page.path").exists })
        sleep(2)
        d.shot("opened-project")
        d.app.terminate(); d.app.launch()
        _ = composer.waitForExistence(timeout: 40)
        d.step("the thread is open again", timeout: 20, act: {}, expect: { msg2.exists })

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

        // the other sigils in the composer, by the same rules: the word being typed is text, an ended word the hub knows is a pill, one that names nothing stays text
        d.type(composer, "see >fix-the-lag in %rocket-lab then @pi")
        sleep(2)
        d.step("Backspace in a bot's word being typed takes one letter", timeout: 5, act: { back() }, expect: { draft() == "see >fix-the-lag in %rocket-lab then @p" })
        d.step("back to the project's pill: the letters before it go one by one", timeout: 5, act: { back(8) }, expect: { draft() == "see >fix-the-lag in %rocket-lab" })
        d.step("Backspace after the project's pill takes the whole pill", timeout: 5, act: { back() }, expect: { draft() == "see >fix-the-lag in " })
        d.step("back to the thread's pill", timeout: 5, act: { back(4) }, expect: { draft() == "see >fix-the-lag" })
        d.step("Backspace after the thread's pill takes the whole pill", timeout: 5, act: { back() }, expect: { draft() == "see " })
        d.type(composer, "@ghost and ")
        sleep(2)
        d.step("a word that names nothing stays text: Backspace takes its letters one by one", timeout: 5, act: { back(6) }, expect: { draft() == "see @ghos" })
        clear()
        // a pick of a thread from the mention bar is a pill at once
        d.type(composer, ">fix")
        let pickThread = d.app.buttons.matching(NSPredicate(format: "label CONTAINS %@", ">Fix the lag")).firstMatch
        d.step("the bar offers the thread", timeout: 15, act: {}, expect: { pickThread.exists })
        d.step("a pick puts the thread's word in the draft", timeout: 10, act: { d.tap(pickThread) }, expect: { draft() == ">fix-the-lag " })
        d.step("the picked word is a pill: after the space, one Backspace takes it whole", timeout: 5, act: { back(2) }, expect: { draft().isEmpty || draft() == "Message" })
        clear()
        // every kind side by side with a skill's pill: a picture; then a bot's and a room's and a model's pill go whole too
        let kinds = "see >fix-the-lag %rocket-lab @pip #bringup &claude/opus $pdf-tools @ghost"
        d.type(composer, kinds + " ")
        sleep(3)
        d.step("the draft with every kind is kept as written", timeout: 5, act: {}, expect: { draft() == kinds + " " })
        d.shot("composer-kinds-light")
        d.step("back over @ghost letter by letter and the skill's pill whole", timeout: 5, act: { back(9) }, expect: { draft() == "see >fix-the-lag %rocket-lab @pip #bringup &claude/opus " })
        d.step("Backspace after the model's pill takes the whole pill", timeout: 5, act: { back(2) }, expect: { draft() == "see >fix-the-lag %rocket-lab @pip #bringup " })
        d.step("and the room's", timeout: 5, act: { back(2) }, expect: { draft() == "see >fix-the-lag %rocket-lab @pip " })
        d.step("and the bot's", timeout: 5, act: { back(2) }, expect: { draft() == "see >fix-the-lag %rocket-lab " })
        clear()
        d.step("the box is empty after the other sigils", timeout: 5, act: {}, expect: { draft().isEmpty || draft() == "Message" })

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
        // dark, larger text: every kind in the box beside a skill's pill, then sent (the message shows them at once, then as the hub has them)
        // (the Q above may sit anywhere in the draft: the caret to the text's end first, so Backspace takes all of it)
        for _ in 0..<3 where !(draft().isEmpty || draft() == "Message") {
            composer.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 1)).withOffset(CGVector(dx: -8, dy: -10)).tap(); sleep(1)
            clear()
        }
        d.type(composer, kinds)
        sleep(3)
        d.step("the draft with every kind, dark", timeout: 5, act: {}, expect: { draft() == kinds })
        d.shot("composer-kinds-dark")
        d.step("sent, every kind is a pill in the message", timeout: 30, act: { d.tap(d.el("thread.send")) },
               expect: { d.label("see Thread Fix the lag Project Rocket lab Bot Pip Room bringup Model").exists })
        sleep(2)
        d.shot("sent-kinds-dark")
    }
}
