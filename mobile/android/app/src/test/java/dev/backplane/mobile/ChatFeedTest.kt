package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class ChatFeedTest {
    @Test fun tailChanges() {
        assertFalse(chatUnread(false, "a", "a", false))
        assertTrue(chatUnread(false, "a", "b", false))
        assertTrue(chatUnread(true, "b", "b", false))
        assertFalse(chatUnread(true, "b", "c", true))
    }
}
