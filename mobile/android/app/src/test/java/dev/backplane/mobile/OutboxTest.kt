package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class OutboxTest {
    private val two = Outbox().push("h", "t1", "first\nmore", "c1").push("h", "t2", "other", "c2").push("h", "t1", "second", "c3")

    @Test fun pushKeepsOrderAndIgnoresARepeatedClientId() {
        assertEquals(listOf("c1", "c2", "c3"), two.items.map { it.clientId })
        assertEquals(two, two.push("h", "t1", "again", "c1"))
    }

    @Test fun nextIsTheOldestForThisHubAndSentMovesOn() {
        val o = two.push("g", "x", "elsewhere", "c0").let { Outbox(listOf(it.items.last()) + it.items.dropLast(1)) }
        assertEquals("c0", o.next("g")?.clientId)
        var h = o; val order = mutableListOf<String>()
        while (true) { val n = h.next("h") ?: break; order += n.clientId; h = h.sent(n.clientId) }
        assertEquals(listOf("c1", "c2", "c3"), order)
        assertEquals(listOf("c0"), h.items.map { it.clientId })
        assertNull(Outbox().next("h"))
    }

    @Test fun nextLeavesOutThreadsBehindPictures() {
        assertEquals("c2", two.next("h", setOf("t1"))?.clientId); assertEquals(null, two.next("h", setOf("t1", "t2"))); assertEquals("c1", two.next("h")?.clientId)
    }

    @Test fun theDictatedMarkIsKept() {
        val o = Outbox().push("h", "t", "a", "c", voice = "{\"stt\":\"x\"}").push("h", "t", "b", "d"); assertEquals(o, Outbox.decode(o.encode())); assertEquals("{\"stt\":\"x\"}", Outbox.decode(o.encode()).item("c")?.voice)
    }

    @Test fun persistenceRoundTrips() {
        assertEquals(two, Outbox.decode(two.encode()))
        assertEquals("first\nmore", Outbox.decode(two.encode()).item("c1")?.text)
        assertEquals(Outbox(), Outbox.decode(null)); assertEquals(Outbox(), Outbox.decode("not json")); assertEquals(Outbox(), Outbox.decode(Outbox().encode()))
    }

    /** A text on its way is kept, but it has a bubble: no row, and it is not sent a second time beside that. After a start nothing is on its way. */
    @Test fun aTextOnItsWayIsKeptAndShownOnce() {
        val o = Outbox().push("h", "t", "a", "c1").push("h", "t", "b", "c2")
        assertEquals("c2", o.next("h", going = setOf("c1"))?.clientId); assertNull(o.next("h", going = setOf("c1", "c2")))
        assertEquals(listOf("c2"), o.rows("h", "t", setOf("c1")).map { it.msg })
        val back = Outbox.decode(o.encode()); assertEquals("c1", back.next("h")?.clientId); assertEquals(listOf("c1", "c2"), back.rows("h", "t").map { it.msg })
    }
    @Test fun aForgottenHubsMessagesGo() {
        val o = Outbox().push("h", "t", "a", "c1").push("g", "t", "b", "c2").forget("h"); assertEquals(listOf("c2"), o.items.map { it.clientId })
    }
    /** The hub posts a clientId once: every further try must carry the first one's, also when the app was started again in between. */
    @Test fun everyTryIsTheSameMessage() {
        var o = Outbox().push("h", "t", "a", "c1", mapOf("id" to "m", "text" to "q"), "{\"stt\":\"x\"}"); val first = o.item("c1")!!.request().toString()
        assertTrue(first, first.contains("\"clientId\":\"c1\""))
        repeat(3) { o = Outbox.decode(o.encode()).push("h", "t", "a", "c1"); assertEquals(1, o.items.size); assertEquals(first, o.next("h")!!.request().toString()) }
    }

    @Test fun aNewThreadsTextBelongsToOneComputer() {
        val a = BoxDraft.key("desk:3797", "new/p1"); val b = BoxDraft.key("desk:37970", "new/p1"); val room = BoxDraft.key("desk:3797", "room/r1")
        assertEquals(3, setOf(a, b, room).size)
        // forgetting one computer takes its texts, never another's and never a thread's draft
        assertEquals(listOf(a, room), BoxDraft.of("desk:3797", listOf(a, "t123", b, room)))
    }

    @Test fun aTypedAnswerBelongsToOneQuestion() {
        val a = BoxDraft.key("desk:3797", BoxDraft.ask("t1", "q1")); val all = listOf(a, BoxDraft.key("desk:3797", BoxDraft.ask("t1", "q2")), BoxDraft.key("desk:3797", BoxDraft.ask("t2", "q1")), BoxDraft.key("lap:3797", BoxDraft.ask("t1", "q1")), "t1")
        assertEquals(5, all.toSet().size) // never the thread's own draft, another question's or another computer's
        assertEquals(all.take(3), BoxDraft.of("desk:3797", all)) // forgotten with its computer
    }

    @Test fun wordsOfAClosedQuestionGoWhereTheyBelong() {
        assertEquals(BoxDraft.Closed.GONE, BoxDraft.closed("blue", "")); assertEquals(BoxDraft.Closed.GONE, BoxDraft.closed("blue", "mine")) // answered, here or elsewhere
        assertEquals(BoxDraft.Closed.FIELD, BoxDraft.closed("", " \n")); assertEquals(BoxDraft.Closed.FIELD, BoxDraft.closed(null, "")) // the hub restarted
        assertEquals(BoxDraft.Closed.STAY, BoxDraft.closed("", "mine")) // never into words that are there
        // closed while the phone was away: the page has no card for it
        val keys = listOf("desk ask/t1/q1", "desk ask/t1/q2", "desk ask/t10/q3", "other ask/t1/q4", "t1", "desk new/p1", "desk ask/m~t1/q5")
        assertEquals(listOf("desk ask/t1/q2"), BoxDraft.closedAway("desk", "t1", listOf("q1"), keys))
        assertEquals(listOf("desk ask/t1/q1", "desk ask/t1/q2"), BoxDraft.closedAway("desk", "t1", emptyList(), keys))
        assertEquals(emptyList<String>(), BoxDraft.closedAway("desk", "m~t1", emptyList(), keys))
    }

    /** Words changed: the same id. Words taken out and others typed: another thread. */
    @Test fun emptiedWordsAreAnotherThread() {
        var n = 0; val disk = HashMap<String, String>(); val box = BoxDraft.key("desk:3797", "new/p1"); var text = ""
        fun id() = BoxDraft.start(box, emptyList(), { disk[it] ?: "" }, { k, v -> disk[k] = v }) { "id${++n}" }.first
        fun type(t: String, starting: Boolean = false) { if (BoxDraft.emptied(text, t, starting)) disk.remove(BoxDraft.idKey(box)); text = t }
        type("words"); assertEquals("id1", id()); type("other words"); assertEquals("id1", id())
        type("", starting = true); type("new"); assertEquals("id1", id()) // a Start on its way: its answer decides
        type(""); type("new words"); assertEquals("id2", id())
        text = ""; type(""); assertEquals("id2", id()) // empty from the beginning: pictures or a video only
    }

    @Test fun startAgainNamesTheSameThread() {
        var n = 0; val disk = HashMap<String, String>(); val box = BoxDraft.key("desk:3797", "new/p1")
        fun id(d: HashMap<String, String>) = BoxDraft.start(box, listOf(10, 20), { d[it] ?: "" }, { k, v -> d[k] = v }) { "id${++n}" }.first
        assertEquals("id1", id(disk)); disk[box] = "other words"; assertEquals("id1", id(disk))
        assertEquals("id1", id(HashMap(disk))) // an app started anew reads what is on disk
        assertEquals("id1" to true, BoxDraft.start(box, listOf(10, 20), { disk[it] ?: "" }, { _, _ -> }) { "" }); assertEquals("id1" to false, BoxDraft.start(box, emptyList(), { disk[it] ?: "" }, { _, _ -> }) { "" })
        assertEquals(listOf(BoxDraft.idKey(box)), BoxDraft.of("desk:3797", listOf(BoxDraft.idKey(box), "t1"))) // it goes with its computer
        disk.remove(BoxDraft.idKey(box)); assertEquals("id2", id(disk)) // the thread was there: the next Start is another one
        assertEquals(null, BoxDraft.left("words", null)); assertEquals(null, BoxDraft.left(" words\n", "words")); assertEquals(null, BoxDraft.left("", "words"))
        assertEquals("other words", BoxDraft.left("other words", "words")); assertEquals("words", BoxDraft.left("words", ""))
    }
    @Test fun newThreadSaysOfflineOnlyWithoutALine() {
        assertEquals("Offline", BoxDraft.still("Offline", "Offline", false)); assertEquals("", BoxDraft.still("Offline", "Offline", true))
        assertEquals("The hub did not answer", BoxDraft.still("The hub did not answer", "Offline", true)) // still true with a line
    }

    // ---- what a new thread is asked for with
    @Test fun aNewThreadIsAskedForWithThePicksAlone() {
        fun sent(c: DNewThreadChoice) = c.into(org.json.JSONObject(), skipEmpty = true).let { o -> o.keys().asSequence().associateWith { o.getString(it) } }
        assertEquals(emptyMap<String, String>(), sent(DNewThreadChoice())) // the rest is the hub's default, as on the desktop
        assertEquals(mapOf("provider" to "claude", "model" to "", "runtime" to "approval-required"), sent(DNewThreadChoice().set("provider", "claude").set("runtime", "approval-required"))) // the default model is a pick too
    }
    @Test fun theNewThreadScreenSaysTheApprovalLevelTheHubSays() {
        fun of(s: String) = parsePicker(org.json.JSONObject(s)).approval
        assertEquals("Full access", of("""{"chip":"claude / opus / auto","sections":[{"title":"Permissions","action":"runtime","choices":[{"label":"Approval required","value":"approval-required","on":false},{"label":"Full access","value":"full-access","on":true}]}]}"""))
        assertEquals("", of("""{"chip":"x","sections":[]}"""))
    }

    // a pressed Start that waits for the line
    private val pressed = StartWait(1_000_000, "aa", "p1", DNewThreadChoice(provider = "claude", model = ""), listOf(10, 20), left = false)
    private fun StartWait.at(now: Long, mark: String = "aa", pics: List<Int> = listOf(10, 20), once: Boolean = true) = goes(now, mark, pics, once)
    @Test fun aStartGoesByItselfForHalfAnHour() {
        assertTrue(pressed.at(1_000_000)); assertTrue(pressed.at(1_000_000 + 30 * 60_000L)); assertFalse(pressed.at(1_000_001 + 30 * 60_000L))
        assertFalse(pressed.at(999_999)) // the phone's clock went back: too old, not young
    }
    @Test fun aStartGoesOnlyAsItWasPressed() {
        assertFalse(pressed.at(1_000_000, mark = "bb")) // a computer paired anew at the same address
        assertFalse(pressed.at(1_000_000, pics = emptyList())) // the app was started anew: its pictures are gone, and it never goes without them
        val left = pressed.copy(left = true)
        assertTrue(left.at(1_000_000)); assertFalse(left.at(1_000_000, once = false)); assertTrue(pressed.at(1_000_000, once = false)) // an older hub could make a second thread
        assertFalse(left.copy(project = "m1~p1").at(1_000_000)) // a linked machine could too: this hub's word is not its word
        assertTrue(pressed.copy(project = "m1~p1").at(1_000_000)) // it never left the phone
    }
    @Test fun aWaitingStartIsKeptAmongTheDrafts() {
        assertEquals(pressed, StartWait.decode(pressed.encode())); assertEquals(null, StartWait.decode("")); assertEquals(null, StartWait.decode("{broken"))
        val box = BoxDraft.key("desk:3797", "new/p1"); val keys = listOf(box, BoxDraft.idKey(box), BoxDraft.waitKey(box), "t1", BoxDraft.waitKey(BoxDraft.key("other:1", "new/p1")))
        assertEquals(listOf(box), BoxDraft.waiting("desk:3797", keys))
        assertEquals(keys.take(3), BoxDraft.of("desk:3797", keys)) // forgotten with its computer
    }

    // ---- Edit on a waiting message
    @Test fun wordsTakenBackGoUnderWhatTheDraftHolds() {
        assertEquals("waited", Outbox.draft("", "waited")); assertEquals("waited", Outbox.draft(" \n", "waited")); assertEquals("typed\n\nwaited", Outbox.draft("typed \n", "waited"))
    }
    /** The hub takes the message out, then answers. A page's own scope is cancelled when it is left, and the words went with it. DataClient and a page need Android, so who asks, and what comes first after the answer, is read in the source. */
    @Test fun aWaitingMessageTakenBackDoesNotNeedItsPage() {
        fun src(name: String) = java.io.File("src/main/java/dev/backplane/mobile/$name").readText()
        fun part(s: String, from: String, to: String): String { val at = s.indexOf(from); assertTrue("no $from", at >= 0); return s.substring(at, s.indexOf(to, at + from.length).let { if (it < 0) s.length else it }) }
        val strip = part(src("DataExtras.kt"), "fun QueueStrip(", "\n}\n")
        assertFalse("the strip asks in its page's scope", "rememberCoroutineScope" in strip || "scope.launch" in strip)
        val client = src("DataClient.kt")
        assertTrue("scope.launch { try { queueAct(tid, b)" in part(client, "fun queuePress(", "\n    }\n"))
        val act = part(client, "suspend fun queueAct(", "\n    }\n"); val back = act.indexOf("backToDraft(tid, words)")
        assertTrue("the words wait for another answer", back > act.indexOf("call(\"queue.act\"") && back < act.indexOf("loadQueue(tid)"))
        assertTrue("backToDraft(tid, it.text)" in part(client, "fun outboxAct(", "\n    }\n"))
    }
}
