package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class ChatFeedTest {
    @Test fun tailChanges() {
        val rows = listOf("older", "a", "b", "c")
        assertEquals(0, chatUnread(0, "c", rows, false) { it })
        assertEquals(3, chatUnread(1, "a", rows, false) { it })
        assertEquals(0, chatUnread(3, "c", rows, true) { it })
    }
}
