package dev.backplane.mobile

import org.junit.Assert.assertEquals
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
}
