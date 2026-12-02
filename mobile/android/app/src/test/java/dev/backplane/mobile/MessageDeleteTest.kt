package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** Delete message (feature `delete`): the same rules as the desktop's screens/msgdel.rs and iOS's MessageDelete.swift. */
class MessageDeleteTest {
    @Test fun onlyLoggedMessagesOfThePersonOrAnAgentOfferDelete() {
        assertTrue(MessageDelete.of("m1", "user")); assertTrue(MessageDelete.of("a1", "assistant"))
        assertFalse("the reply being written", MessageDelete.of("live:t1", "assistant", live = true))
        assertFalse(MessageDelete.of("live:t1", "assistant")); assertFalse(MessageDelete.of("a1", "assistant", live = true))
        assertFalse("still sending", MessageDelete.of("c-1", "user", sending = true)); assertFalse(MessageDelete.of("local:7", "user"))
        assertFalse(MessageDelete.of("", "user")); assertFalse(MessageDelete.of("@working:t1", "assistant"))
        for (k in listOf("tool", "step", "note", "ask", "handoff", "term")) assertFalse(k, MessageDelete.of("x1", k))
    }
    @Test fun aRoomsPostButNeverAGuardsNoteOrAnotherMachinesRoom() {
        assertTrue(MessageDelete.post("r1", "p1", "")); assertTrue(MessageDelete.post("r1", "p1", "Ada"))
        assertFalse(MessageDelete.post("r1", "p1", "hub")); assertFalse(MessageDelete.post("L~r1", "p1", "")); assertFalse(MessageDelete.post("r1", "", "")); assertFalse(MessageDelete.post("", "p1", ""))
    }
    @Test fun whatIsSentAndWhatTheHubsRemovalDoes() {
        assertEquals(mapOf("thread" to "t1", "id" to "m1"), MessageDelete.param("t1", "m1"))
        assertEquals(mapOf("room" to "r1", "id" to "p1"), MessageDelete.postParam("r1", "p1"))
        val l = listOf("m1", "a1", "m2")
        assertEquals(listOf("m1", "m2"), MessageDelete.without(l, "a1") { it })
        assertSame("nothing to remove: the same list, no redraw", l, MessageDelete.without(l, "zz") { it })
        assertEquals(emptyList<String>(), MessageDelete.without(listOf("m1"), "m1") { it })
    }
}
