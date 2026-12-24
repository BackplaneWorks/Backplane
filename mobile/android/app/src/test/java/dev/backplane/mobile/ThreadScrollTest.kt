package dev.backplane.mobile

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ThreadScrollTest {

    @Test fun finalDeltaDuringMotionFollowsOnlyAtRestAndWhilePinned() {
        val pinned = ThreadScroll.shouldFollow(true, moving = true, canScrollForward = false)
        assertFalse(ThreadScroll.canFollowTail(pinned, moving = true))
        assertTrue(ThreadScroll.canFollowTail(pinned, moving = false))
        val detached = ThreadScroll.shouldFollow(true, moving = true, canScrollForward = true)
        assertFalse(ThreadScroll.canFollowTail(detached, moving = false))
    }
}
