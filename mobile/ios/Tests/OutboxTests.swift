// Outbox (Backplane/Outbox.swift), an XCTest: scripts/mobile/ios-outbox-test.sh builds it as a Swift package of Outbox.swift and this file and runs `swift test`.
import XCTest
@testable import OutboxKit

final class OutboxTests: XCTestCase {
    func testATypedAnswerBelongsToOneQuestion() {
        let all = [BoxDraft.key("desk:3797", BoxDraft.ask("t1", "q1")), BoxDraft.key("desk:3797", BoxDraft.ask("t1", "q2")), BoxDraft.key("desk:3797", BoxDraft.ask("t2", "q1")), BoxDraft.key("lap:3797", BoxDraft.ask("t1", "q1")), "t1"]
        XCTAssertEqual(Set(all).count, 5) // never the thread's own draft, another question's or another computer's
        XCTAssertEqual(BoxDraft.of("desk:3797", all), Array(all.prefix(3))) // forgotten with its computer
    }

    func testWordsOfAClosedQuestionGoWhereTheyBelong() {
        XCTAssertEqual(BoxDraft.closed("blue", field: ""), .gone); XCTAssertEqual(BoxDraft.closed("blue", field: "mine"), .gone) // answered, here or elsewhere
        XCTAssertEqual(BoxDraft.closed("", field: " \n"), .field); XCTAssertEqual(BoxDraft.closed(nil, field: ""), .field) // the hub restarted
        XCTAssertEqual(BoxDraft.closed("", field: "mine"), .stay) // never into words that are there
        // closed while the phone was away: the page has no card for it
        let keys = ["desk ask/t1/q1", "desk ask/t1/q2", "desk ask/t10/q3", "other ask/t1/q4", "t1", "desk new/p1", "desk ask/m~t1/q5"]
        XCTAssertEqual(BoxDraft.closedAway("desk", "t1", shown: ["q1"], keys), ["desk ask/t1/q2"])
        XCTAssertEqual(BoxDraft.closedAway("desk", "t1", shown: [], keys), ["desk ask/t1/q1", "desk ask/t1/q2"])
        XCTAssertEqual(BoxDraft.closedAway("desk", "m~t1", shown: [], keys), [])
    }

    func testPushKeepsOrderAndSkipsEmptyAndRepeats() {
        var o = Outbox()
        o.push(thread: "t1", text: "first", clientId: "c1")
        o.push(thread: "t2", text: "other thread", clientId: "c2")
        o.push(thread: "t1", text: "  \n ", clientId: "c3")      // blank: nothing kept
        o.push(thread: "t1", text: "again", clientId: "c1")      // the same clientId: kept once
        o.push(thread: "t1", text: "second\n", clientId: "c4")
        XCTAssertEqual(o.items.map(\.clientId), ["c1", "c2", "c4"])
        XCTAssertEqual(o.items.last?.text, "second", "kept trimmed")
        XCTAssertTrue(o.has("t1")); XCTAssertFalse(o.has("t3"))
    }

    func testRemoveAnswersTheItem() {
        var o = Outbox()
        o.push(thread: "t1", text: "a", clientId: "c1"); o.push(thread: "t1", text: "b", clientId: "c2")
        XCTAssertEqual(o.remove("c1")?.text, "a")
        XCTAssertNil(o.remove("c1"), "already gone")
        XCTAssertNil(o.remove("nope"))
        XCTAssertEqual(o.items.map(\.clientId), ["c2"])
    }

    func testRowsForThreadInTheHubsShape() {
        var o = Outbox()
        o.push(thread: "t1", text: "\n  Move the socket  \nsecond line", clientId: "c1")
        o.push(thread: "t2", text: "elsewhere", clientId: "c2")
        o.push(thread: "t1", text: String(repeating: "x", count: 300), clientId: "c3")
        let rows = o.rows("t1")
        XCTAssertEqual(rows.map(\.msg), ["c1", "c3"])
        XCTAssertEqual(rows[0].tag, "Unsent")
        XCTAssertEqual(rows[0].text, "Move the socket", "the first line that is not blank")
        XCTAssertEqual(rows[1].text.count, 200, "200 characters at most")
        XCTAssertEqual(rows[0].buttons, [DQueueButton(label: "Edit", action: "u-edit", value: "c1"), DQueueButton(label: "Remove", action: "u-remove", value: "c1")])
        XCTAssertTrue(o.rows("t3").isEmpty)
        // the same JSON as a hub row: {msg, tag, text, buttons:[{label, action, value}]}
        let j = try! JSONSerialization.jsonObject(with: JSONEncoder().encode(rows[0])) as! [String: Any]
        XCTAssertEqual(Set(j.keys), ["msg", "tag", "text", "buttons"])
        XCTAssertEqual(Set(((j["buttons"] as! [[String: Any]])[0]).keys), ["label", "action", "value"])
        // and a hub row decodes into the same type
        let hub = #"{"msg":"m9","tag":"Refused","text":"no","buttons":[{"label":"Edit","action":"o-edit","value":"m9"}]}"#
        let r = try! JSONDecoder().decode(DQueueRow.self, from: Data(hub.utf8))
        XCTAssertEqual(r, DQueueRow(msg: "m9", tag: "Refused", text: "no", buttons: [DQueueButton(label: "Edit", action: "o-edit", value: "m9")]))
    }

    func testNextToSendIsTheOldestOfAllThreads() {
        var o = Outbox()
        XCTAssertNil(o.next)
        o.push(thread: "t2", text: "one", clientId: "c1")
        o.push(thread: "t1", text: "two", clientId: "c2")
        o.push(thread: "t2", text: "three", clientId: "c3")
        var order: [String] = []
        while let n = o.next { order.append(n.clientId); o.sent(n.clientId) }
        XCTAssertEqual(order, ["c1", "c2", "c3"])
        XCTAssertTrue(o.isEmpty)
    }

    func testTheDictatedMarkIsKept() {
        var o = Outbox(); o.push(thread: "t", text: "a", clientId: "c", voice: "{\"stt\":\"x\"}"); o.push(thread: "t", text: "b", clientId: "d")
        XCTAssertEqual(Outbox.decoded(o.encoded()), o); XCTAssertEqual(Outbox.decoded(o.encoded()).items.map(\.voice), ["{\"stt\":\"x\"}", nil])
    }

    func testNextLeavesOutThreadsBehindPictures() {
        var o = Outbox()
        o.push(thread: "t1", text: "a", clientId: "c1"); o.push(thread: "t2", text: "b", clientId: "c2"); o.push(thread: "t1", text: "c", clientId: "c3")
        XCTAssertEqual(o.next(behind: ["t1"])?.clientId, "c2")
        XCTAssertNil(o.next(behind: ["t1", "t2"]))
        XCTAssertEqual(o.next(behind: [])?.clientId, "c1")
    }

    func testSentDropsOnlyThatOne() {
        var o = Outbox()
        o.push(thread: "t1", text: "a", clientId: "c1"); o.push(thread: "t1", text: "b", clientId: "c2")
        o.sent("c2"); o.sent("unknown")
        XCTAssertEqual(o.items.map(\.clientId), ["c1"])
        XCTAssertEqual(o.next?.clientId, "c1")
    }

    func testPersistenceRoundTrip() {
        var o = Outbox()
        o.push(thread: "t1", text: "ünïcode ✓\nline two", clientId: "c1")
        o.push(thread: "peer~t2", text: "far", clientId: "c2")
        let back = Outbox.decoded(o.encoded())
        XCTAssertEqual(back, o)
        XCTAssertEqual(back.rows("t1"), o.rows("t1"))
        XCTAssertEqual(Outbox.decoded(nil), Outbox(), "no file: empty")
        XCTAssertEqual(Outbox.decoded(Data("not json".utf8)), Outbox(), "a broken file: empty")
    }

    func testDraftGetsTheTextBack() {
        XCTAssertEqual(Outbox.draft("", adding: "hello"), "hello")
        XCTAssertEqual(Outbox.draft("  \n", adding: "hello"), "hello")
        XCTAssertEqual(Outbox.draft("typed \n", adding: "hello"), "typed\n\nhello")
    }

    func testAReplyWaitsWithWhatItAnswers() {
        var o = Outbox()
        o.push(thread: "t1", text: "make it faster", clientId: "c1", replyTo: ["id": "m9", "text": "All done"])
        o.push(thread: "t1", text: "plain", clientId: "c2")
        XCTAssertEqual(o.items.map(\.replyTo), [["id": "m9", "text": "All done"], nil])
        // an outbox written before replies reads back as plain messages
        let old = #"{"items":[{"thread":"t1","text":"hi","clientId":"c3"}]}"#.data(using: .utf8)!
        XCTAssertNil(try JSONDecoder().decode(Outbox.self, from: old).items.first?.replyTo)
        let back = try! JSONDecoder().decode(Outbox.self, from: JSONEncoder().encode(o)); XCTAssertEqual(back, o)
    }

    /// A text on its way is kept, but it has a bubble: no row, and it is not sent a second time beside that. After a start nothing is on its way.
    func testATextOnItsWayIsKeptAndShownOnce() {
        var o = Outbox(); o.push(thread: "t", text: "a", clientId: "c1"); o.push(thread: "t", text: "b", clientId: "c2")
        XCTAssertEqual(o.next(behind: [], going: ["c1"])?.clientId, "c2"); XCTAssertNil(o.next(behind: [], going: ["c1", "c2"]))
        XCTAssertEqual(o.rows("t", going: ["c1"]).map(\.msg), ["c2"])
        let back = Outbox.decoded(o.encoded()); XCTAssertEqual(back.next(behind: [])?.clientId, "c1"); XCTAssertEqual(back.rows("t").map(\.msg), ["c1", "c2"])
    }
    /// The hub posts a clientId once: every further try must carry the first one's, also when the app was started again in between.
    func testEveryTryIsTheSameMessage() {
        var o = Outbox(); o.push(thread: "t", text: "a", clientId: "c1", replyTo: ["id": "m", "text": "q"], voice: #"{"stt":"x"}"#); let first = o.items[0].request as NSDictionary
        XCTAssertEqual(first["clientId"] as? String, "c1"); XCTAssertEqual((first["voice"] as? [String: String])?["stt"], "x")
        for _ in 0..<3 { o = Outbox.decoded(o.encoded()); o.push(thread: "t", text: "a", clientId: "c1"); XCTAssertEqual(o.items.count, 1); XCTAssertEqual(o.next(behind: [])!.request as NSDictionary, first) }
    }

    func testANewThreadsTextBelongsToOneComputer() {
        let a = BoxDraft.key("desk:3797", "new/p1"), b = BoxDraft.key("desk:37970", "new/p1"), room = BoxDraft.key("desk:3797", "room/r1")
        XCTAssertEqual(Set([a, b, room]).count, 3)
        // forgetting one computer takes its texts, never another's and never a thread's draft
        XCTAssertEqual(BoxDraft.of("desk:3797", [a, "t123", b, room]), [a, room])
    }

    /// Words changed: the same id. Words taken out and others typed: another thread.
    func testEmptiedWordsAreAnotherThread() {
        var n = 0, disk: [String: String] = [:], text = ""; let box = BoxDraft.key("desk:3797", "new/p1")
        func id() -> String { BoxDraft.start(box, pics: [], get: { disk[$0] }, put: { disk[$0] = $1 }, fresh: { n += 1; return "id\(n)" }).id }
        func type(_ t: String, starting: Bool = false) { if BoxDraft.emptied(text, t, starting: starting) { disk[BoxDraft.idKey(box)] = nil }; text = t }
        type("words"); XCTAssertEqual(id(), "id1"); type("other words"); XCTAssertEqual(id(), "id1")
        type("", starting: true); type("new"); XCTAssertEqual(id(), "id1") // a Start on its way: its answer decides
        type(""); type("new words"); XCTAssertEqual(id(), "id2")
        text = ""; type(""); XCTAssertEqual(id(), "id2") // empty from the beginning: pictures or a video only
    }

    func testStartAgainNamesTheSameThread() {
        var n = 0, disk: [String: String] = [:]; let box = BoxDraft.key("desk:3797", "new/p1")
        func id() -> String { BoxDraft.start(box, pics: [10, 20], get: { disk[$0] }, put: { disk[$0] = $1 }, fresh: { n += 1; return "id\(n)" }).id }
        XCTAssertEqual(id(), "id1"); disk[box] = "other words"; XCTAssertEqual(id(), "id1")
        disk = try! JSONDecoder().decode([String: String].self, from: JSONEncoder().encode(disk)); XCTAssertEqual(id(), "id1") // an app started anew reads what is on disk
        XCTAssertTrue(BoxDraft.start(box, pics: [10, 20], get: { disk[$0] }, put: { _, _ in }, fresh: { "" }).samePics); XCTAssertFalse(BoxDraft.start(box, pics: [], get: { disk[$0] }, put: { _, _ in }, fresh: { "" }).samePics)
        XCTAssertEqual(BoxDraft.of("desk:3797", [BoxDraft.idKey(box), "t1"]), [BoxDraft.idKey(box)]) // it goes with its computer
        disk[BoxDraft.idKey(box)] = nil; XCTAssertEqual(id(), "id2") // the thread was there: the next Start is another one
        XCTAssertNil(BoxDraft.left("words", first: nil)); XCTAssertNil(BoxDraft.left(" words\n", first: "words")); XCTAssertNil(BoxDraft.left("", first: "words"))
        XCTAssertEqual(BoxDraft.left("other words", first: "words"), "other words"); XCTAssertEqual(BoxDraft.left("words", first: ""), "words")
    }

    func testNewThreadSaysOfflineOnlyWithoutALine() {
        XCTAssertEqual(BoxDraft.still("Offline", online: false), "Offline"); XCTAssertEqual(BoxDraft.still("Offline", online: true), "")
        XCTAssertEqual(BoxDraft.still("The hub did not answer", online: true), "The hub did not answer") // still true with a line
    }

    // a pressed Start that waits for the line
    private let pressed = StartWait(at: 1_000_000, mark: "aa", project: "p1", choice: ["provider": "claude", "model": ""], pics: [10, 20])
    private func goes(_ w: StartWait, _ now: Int = 1_000_000, mark: String = "aa", pics: [Int] = [10, 20], once: Bool = true) -> Bool { w.goes(now, mark: mark, pics: pics, once: once) }
    func testAStartGoesByItselfForHalfAnHour() {
        XCTAssertTrue(goes(pressed)); XCTAssertTrue(goes(pressed, 1_000_000 + 30 * 60_000)); XCTAssertFalse(goes(pressed, 1_000_001 + 30 * 60_000))
        XCTAssertFalse(goes(pressed, 999_999)) // the phone's clock went back: too old, not young
    }
    func testAStartGoesOnlyAsItWasPressed() {
        XCTAssertFalse(goes(pressed, mark: "bb")) // a computer paired anew at the same address
        XCTAssertFalse(goes(pressed, pics: [])) // the app was started anew: its pictures are gone, and it never goes without them
        var left = pressed; left.left = true
        XCTAssertTrue(goes(left)); XCTAssertFalse(goes(left, once: false)); XCTAssertTrue(goes(pressed, once: false)) // an older hub could make a second thread
        var linked = pressed; linked.project = "m1~p1"
        XCTAssertTrue(goes(linked)) // it never left the phone
        linked.left = true; XCTAssertFalse(goes(linked)) // a linked machine could make a second too: this hub's word is not its word
    }
    func testAWaitingStartIsKeptAmongTheDrafts() {
        XCTAssertEqual(StartWait.decoded(pressed.encoded), pressed); XCTAssertNil(StartWait.decoded(nil)); XCTAssertNil(StartWait.decoded("{broken"))
        let box = BoxDraft.key("desk:3797", "new/p1"), keys = [box, BoxDraft.idKey(box), BoxDraft.waitKey(box), "t1", BoxDraft.waitKey(BoxDraft.key("other:1", "new/p1"))]
        XCTAssertEqual(BoxDraft.waiting("desk:3797", keys), [box])
        XCTAssertEqual(BoxDraft.of("desk:3797", keys), Array(keys.prefix(3))) // forgotten with its computer
    }
}
