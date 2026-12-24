package dev.backplane.mobile

import org.junit.Assert.assertFalse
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
}
