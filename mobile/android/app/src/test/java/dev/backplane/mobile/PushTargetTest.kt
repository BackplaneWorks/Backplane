package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PushTargetTest {
    @Test
    fun parsesThreadAskSubRoomAccountAndSettingsUrls() {
        val sub = PushTarget.parseUrl("backplane://thread/t1?ask=a7&sub=call_2")
        assertEquals("t1", sub.thread)
        assertEquals("a7", sub.ask)
        assertEquals("call_2", sub.sub)

        val room = PushTarget.parseUrl("backplane://room/r42")
        assertEquals("r42", room.room)

        val acct = PushTarget.parseUrl("backplane://account/claude-1")
        assertEquals("claude-1", acct.account)

        val set = PushTarget.parseUrl("backplane://settings/notifications")
        assertEquals("notifications", set.settings)
    }

    @Test
    fun mergesExplicitExtrasWithDeepLinkUrlFallback() {
        val merged = PushTarget.fromFields(
            thread = "t1",
            ask = "a9",
            sub = "sub_3",
            url = "backplane://thread/t1?ask=a1",
            hub = "https://hub.example",
        )
        assertFalse(merged.isEmpty)
        assertEquals("t1", merged.thread)
        assertEquals("a9", merged.ask)
        assertEquals("sub_3", merged.sub)
        assertEquals("https://hub.example", merged.hub)

        val acct = PushTarget.fromFields(link = "account:codex-1", thread = "t1")
        assertEquals("codex-1", acct.account)

        val empty = PushTarget.fromFields()
        assertTrue(empty.isEmpty)
    }
}
