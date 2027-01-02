package dev.backplane.mobile

import androidx.compose.foundation.MutatePriority
import androidx.compose.foundation.gestures.ScrollableState
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ThreadScrollTest {

    @Test fun latestInterruptsDragAndFlingOnFirstTap() = runBlocking {
        for (priority in listOf(MutatePriority.UserInput, MutatePriority.Default)) {
            var offset = 500f
            val state = ScrollableState { delta -> offset += delta; delta }
            val old = launch(start = CoroutineStart.UNDISPATCHED) {
                state.scroll(priority) {
                    scrollBy(-100f)
                    awaitCancellation()
                }
            }
            assertTrue(state.isScrollInProgress)
            state.jumpToLatest {
                assertTrue(old.isCancelled)
                state.scroll { scrollBy(1000f - offset) }
            }
            old.join()
            assertEquals(1000f, offset, 0f)
            assertFalse(state.isScrollInProgress)
            state.scroll(MutatePriority.UserInput) { scrollBy(-10f) }
            assertEquals(990f, offset, 0f)
        }
    }

    @Test fun finalDeltaDuringMotionFollowsOnlyAtRestAndWhilePinned() {
        val pinned = ThreadScroll.shouldFollow(true, moving = true, canScrollForward = false)
        assertFalse(ThreadScroll.canFollowTail(pinned, moving = true))
        assertTrue(ThreadScroll.canFollowTail(pinned, moving = false))
        val detached = ThreadScroll.shouldFollow(true, moving = true, canScrollForward = true)
        assertFalse(ThreadScroll.canFollowTail(detached, moving = false))
    }

    @Test fun onlyBackFromAPageOverTheThreadFindsTheReadersPlace() {
        val p = ReadingPlace()
        p.leave("t1", ScrollAnchor("e5", 12)); p.keepFor("t1")
        assertEquals("the viewer over it, then Back", ScrollAnchor("e5", 12), p.of("t1"))
        assertEquals(null, p.of("t2"))
        p.keepFor(null); p.keepFor("t1")
        assertEquals("by the list, a notification or a link", null, p.of("t1"))
        p.leave("t1", null); p.keepFor("t1")
        assertEquals("left at its end", null, p.of("t1"))
    }

    // A short thread opens inside the runway: that must not use up the first scroll (the "load earlier" tap it used to need).
    @Test fun theFirstScrollUpAsksAndEachPageIsAskedForOnce() {
        val g = OlderGate()
        assertFalse(g.shouldAsk(inside = false, ready = true, cursor = "c1", drag = 0))
        assertTrue(g.shouldAsk(inside = true, ready = true, cursor = "c1", drag = 1))
        assertFalse(g.shouldAsk(inside = true, ready = true, cursor = "c1", drag = 1))
        assertFalse("the beginning of the conversation", g.shouldAsk(inside = true, ready = true, cursor = null, drag = 1))
    }

    @Test fun theRunwayIsTwoScreensOfRows() {
        assertTrue(ThreadScroll.inRunway(following = false, first = 12, visible = 6))
        assertFalse(ThreadScroll.inRunway(following = false, first = 13, visible = 6))
        assertFalse("pinned to the end", ThreadScroll.inRunway(following = true, first = 0, visible = 6))
        assertFalse("not laid out", ThreadScroll.inRunway(following = false, first = 0, visible = 0))
    }

    @Test fun aParkedReaderPullsABoundedChainAndTheNextDragGoesOn() {
        val g = OlderGate()
        assertEquals(4, (0 until 50).count { g.shouldAsk(inside = true, ready = true, cursor = "c$it", drag = 1) })
        assertTrue(g.shouldAsk(inside = true, ready = true, cursor = "c50", drag = 2))
        assertEquals("an untouched, part-empty screen", 5, OlderGate(maxChain = 5).let { f -> (0 until 50).count { f.shouldAsk(inside = true, ready = true, cursor = "c$it", drag = 0) } })
    }

    @Test fun tallPagesNeverReachTheCapInOneFling() {
        val g = OlderGate()
        assertEquals(20, (0 until 20).count { n ->
            g.shouldAsk(inside = true, ready = true, cursor = "c$n", drag = 1).also { g.shouldAsk(inside = false, ready = true, cursor = null, drag = 1) }
        })
    }

    @Test fun aFailureHoldsUntilRetryOrTheHubIsBack() {
        val g = OlderGate()
        assertTrue(g.shouldAsk(inside = true, ready = true, cursor = "c1", drag = 1))
        assertFalse(g.shouldAsk(inside = true, ready = false, cursor = "c1", drag = 1))
        assertTrue(g.shouldAsk(inside = true, ready = true, cursor = "c1", drag = 1))
    }

    @Test fun theAnchorIsTheRowItselfWhereverOlderRowsPutIt() {
        fun e(id: String) = DEntry(id, "user", id, 1)
        val before = DataFold.rows(listOf(e("a"), e("b"), e("c")), false)
        val held = SnapshotCache.captureAnchorEntryId(1, before)
        assertEquals("b", held)
        val after = DataFold.rows(listOf(e("x"), e("y"), e("a"), e("b"), e("c")), false)
        assertEquals(3 to 12, SnapshotCache.resolveScrollAnchorIndex(ScrollAnchor(held, 12), after))
    }
}
