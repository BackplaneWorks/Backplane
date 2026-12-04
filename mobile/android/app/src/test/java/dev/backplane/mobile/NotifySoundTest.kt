package dev.backplane.mobile

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NotifySoundTest {
    @Test
    fun trackerDoesNotChimeOnHydrationAndCoalescesBursts() {
        val t = NeedsSoundTracker(3000L)
        assertFalse("initial hydration never chimes", t.observe(listOf("t1"), enabled = true, nowMs = 1000L))
        assertFalse("unchanged needs never chimes", t.observe(listOf("t1"), enabled = true, nowMs = 5000L))
        assertTrue("new need chimes", t.observe(listOf("t1", "t2"), enabled = true, nowMs = 6000L))
        assertFalse("burst within cooldown is coalesced", t.observe(listOf("t1", "t2", "t3"), enabled = true, nowMs = 7500L))
        assertTrue("after cooldown chimes again", t.observe(listOf("t1", "t2", "t3", "t4"), enabled = true, nowMs = 9000L))
        assertFalse("muted never chimes", t.observe(listOf("t5"), enabled = false, nowMs = 15000L))
        t.reset()
        assertFalse("post-reset hydration never chimes", t.observe(listOf("t6"), enabled = true, nowMs = 20000L))
    }
}
