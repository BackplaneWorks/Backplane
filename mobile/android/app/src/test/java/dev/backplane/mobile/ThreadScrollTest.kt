package dev.backplane.mobile

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ThreadScrollTest {
    @Test fun prefetchIsBoundedByVisibleRows() {
        assertFalse(ThreadScroll.inRunway(true, 0, 3))
        assertFalse(ThreadScroll.inRunway(false, 0, 0))
        assertTrue(ThreadScroll.inRunway(false, 4, 2))
        assertTrue(ThreadScroll.inRunway(false, 11, 12))
        assertFalse(ThreadScroll.inRunway(false, 17, 100))
    }

    @Test fun finalDeltaDuringMotionFollowsOnlyAtRestAndWhilePinned() {
        val pinned = ThreadScroll.shouldFollow(true, moving = true, canScrollForward = false)
        assertFalse(ThreadScroll.canFollowTail(pinned, moving = true))
        assertTrue(ThreadScroll.canFollowTail(pinned, moving = false))
        val detached = ThreadScroll.shouldFollow(true, moving = true, canScrollForward = true)
        assertFalse(ThreadScroll.canFollowTail(detached, moving = false))
    }

    @Test fun streamingAndPrependingLeaveMotionAlone() {
        assertTrue(ThreadScroll.shouldFollow(true, moving = false, canScrollForward = true))
        assertFalse(ThreadScroll.shouldFollow(true, moving = true, canScrollForward = true))
        assertFalse(ThreadScroll.shouldFollow(false, moving = false, canScrollForward = true))
        assertTrue(ThreadScroll.shouldFollow(false, moving = true, canScrollForward = false))
        assertFalse(ThreadScroll.canRestore(false, true, "e6"))
        assertFalse(ThreadScroll.canRestore(true, false, "e6"))
        assertFalse(ThreadScroll.canRestore(false, false, ""))
        assertTrue(ThreadScroll.canRestore(false, false, "e6"))
    }
}
