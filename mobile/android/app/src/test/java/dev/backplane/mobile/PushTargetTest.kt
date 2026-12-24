package dev.backplane.mobile

import org.junit.Assert.assertEquals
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
}
