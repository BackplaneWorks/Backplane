package dev.backplane.mobile

import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.snapshots.SnapshotStateObserver
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.AlignmentLine
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.unit.IntSize
import org.junit.Assert.*
import org.junit.Test

class TelemetryVisibilityTest {
    @Test fun smallKeyboardAndLandscape() {
        // Both 360x278 with three matches and 592x144 with a file leave a 48dp header.
        // The toolbar and divider take 49dp before the notice's own 6dp of padding.
        val lines = List(3) { Rect(12f, 55f + it * 23, 140f, 78f + it * 23) }
        fun visible(scroll: Int, height: Int = 48) = lines.any {
            noticeLineVisible(it, Rect(0f, scroll.toFloat(), 360f, (scroll + height).toFloat()))
        }
        assertFalse(visible(0))
        assertFalse(visible(7))  // only padding
        assertFalse(visible(8))  // one pixel of text
        assertTrue(visible(30))  // first whole line
        assertTrue(visible(70))  // middle line, even with both ends clipped
        assertFalse(visible(124))
        assertTrue(visible(0, 130))  // IME closed
        assertFalse(noticeLineVisible(lines.first(), Rect(0f, 0f, 13f, 100f)))
        assertFalse(noticeLineVisible(Rect.Zero, Rect.Zero))
    }

    // A card can move without getting new LayoutCoordinates. Only its root bounds matter.
    private class Card(var bounds: Rect) : LayoutCoordinates {
        override var isAttached = true
        override val size get() = IntSize(bounds.width.toInt(), bounds.height.toInt())
        override val parentLayoutCoordinates: LayoutCoordinates? = null
        override val parentCoordinates: LayoutCoordinates? = null
        override val providedAlignmentLines = emptySet<AlignmentLine>()
        override fun get(alignmentLine: AlignmentLine) = AlignmentLine.Unspecified
        override fun localToRoot(relativeToLocal: Offset) = bounds.topLeft + relativeToLocal
        override fun localToWindow(relativeToLocal: Offset) = localToRoot(relativeToLocal)
        override fun windowToLocal(relativeToWindow: Offset) = relativeToWindow - bounds.topLeft
        override fun localPositionOf(sourceCoordinates: LayoutCoordinates, relativeToSource: Offset) = relativeToSource
        override fun localBoundingBoxOf(sourceCoordinates: LayoutCoordinates, clipBounds: Boolean) = bounds
    }

    @Test fun downloadCoversOnlyExposedLineUntilDismissed() {
        // 592x192, one suggestion, 32dp scroll. Only line one fits the 48dp header.
        val origin = Offset(12f, 51f + 23f) // 51px top inset
        val clip = Rect(0f, 0f, 358f, 25f)
        val lines = List(3) { Rect(0f, it * 18f, 358f, it * 18f + 18) }
        var active = true
        val overlays = NoticeOverlays(NoticeOverlay { false }, NoticeOverlay { active }, NoticeOverlay { false })
        val queue = mutableListOf<Runnable>()
        var shown = 0
        val check = NoticeDraw({ overlays.exposes(lines, clip, origin) }) { shown++ }
        check.drawn(queue::add) // requested, waiting for placement
        overlays.downloads.mount()
        active = false
        check.drawn(queue::add) // dismissed before placement but still mounted
        overlays.downloads.placed(Card(Rect(12f, 51f + 5, 580f, 51f + 74)))
        val observer = SnapshotStateObserver { it() }
        var invalidated = false
        observer.start()
        try {
            Snapshot.sendApplyNotifications()
            observer.observeReads(check, { invalidated = true }) { check.drawn(queue::add) }
            assertTrue(queue.isEmpty())
            overlays.downloads.dispose()
            Snapshot.sendApplyNotifications()
            assertTrue(invalidated) // wakes a cached layer without another scroll
        } finally {
            observer.stop()
        }
        assertEquals(0, shown)
        check.drawn(queue::add)
        queue.removeAt(0).run()
        check.drawn(queue::add)
        assertTrue(queue.isEmpty())
        assertEquals(1, shown)
    }

    @Test fun movingCardsAndScrollingText() {
        val lines = List(3) { Rect(0f, it * 23f, 128f, it * 23f + 23) }
        val clip = Rect(0f, 0f, 128f, 69f)
        val downloads = NoticeOverlay { true }
        val link = NoticeOverlay { true }
        val overlays = NoticeOverlays(NoticeOverlay { false }, downloads, link)
        fun exposed(scroll: Float) = overlays.exposes(lines, clip, Offset(12f, 55f - scroll))
        val card = Card(Rect(12f, 40f, 348f, 160f)) // two completed downloads
        downloads.placed(card)
        link.placed(Card(Rect(16f, 160f, 344f, 208f)))
        assertFalse(exposed(0f))
        assertTrue(exposed(38f)) // first line now ends at the card's top
        card.bounds = Rect(12f, 78f, 348f, 160f)
        downloads.placed(card)
        assertTrue(exposed(0f))
        link.placed(Card(Rect(139f, 54f, 221f, 80f))) // even one pixel of overlap
        assertFalse(exposed(0f))
        link.placed(Card(Rect(140f, 54f, 220f, 80f)))
        assertTrue(exposed(0f))
    }

    @Test fun linkMovesOverTextBeforeDispatch() {
        val line = Rect(12f, 55f, 140f, 78f)
        val link = NoticeOverlay { true }
        val card = Card(Rect(16f, 130f, 344f, 168f))
        link.placed(card)
        val queue = mutableListOf<Runnable>()
        var shown = 0
        val check = NoticeDraw({ !link.covers { it.overlaps(line) } }) { shown++ }
        check.drawn(queue::add)
        card.bounds = Rect(16f, 50f, 344f, 88f) // live coordinates before the next placement callback
        queue.removeAt(0).run()
        assertEquals(0, shown)
        link.placed(card)
        check.drawn(queue::add)
        assertTrue(queue.isEmpty())
        card.bounds = Rect(16f, 130f, 344f, 168f)
        link.placed(card)
        check.drawn(queue::add)
        queue.single().run()
        assertEquals(1, shown)
    }

    @Test fun coveredRedrawSupersedesQueuedCheck() {
        var covered = false
        var shown = 0
        val queue = mutableListOf<Runnable>()
        val check = NoticeDraw({ !covered }) { shown++ }
        check.drawn(queue::add)
        covered = true
        check.drawn(queue::add)
        covered = false
        queue.removeAt(0).run()
        assertEquals(0, shown)
        check.drawn(queue::add)
        queue.single().run()
        assertEquals(1, shown)
    }

    @Test fun closeRequiresTheCurrentExposedDrawButOffAndSettingsDoNot() {
        var current = true
        var visible = false
        var shown = 0
        val queue = mutableListOf<Runnable>()
        val check = NoticeDraw({ visible }, { current }) { shown++ }
        check.drawn(queue::add)
        assertFalse(check.allows(requiresExposure = true))
        assertTrue(check.allows(requiresExposure = false))
        visible = true
        assertFalse(check.allows(requiresExposure = true)) // removal is not a draw
        check.drawn(queue::add)
        assertTrue(check.allows(requiresExposure = true))
        queue.removeAt(0).run()
        assertEquals(1, shown)
        assertTrue(check.allows(requiresExposure = true)) // still closable after shown
        visible = false
        assertFalse(check.allows(requiresExposure = true))
        check.drawn(queue::add)
        visible = true
        assertFalse(check.allows(requiresExposure = true))
        check.drawn(queue::add)
        assertTrue(check.allows(requiresExposure = true))
        assertTrue(queue.isEmpty())
        current = false // replacement before recomposition
        assertFalse(check.allows(requiresExposure = true))
        assertFalse(check.allows(requiresExposure = false))
        check.dispose()
        current = true
        assertFalse(check.allows(requiresExposure = true))
        assertFalse(check.allows(requiresExposure = false))
    }

    @Test fun downloadGapAndButtonAreCoveredIndependentlyOfTheMessage() {
        val downloads = NoticeOverlay { false }
        val overlays = NoticeOverlays(NoticeOverlay { false }, downloads, NoticeOverlay { false })
        val clip = Rect(0f, 0f, 360f, 278f)
        val card = Card(Rect(12f, 22f, 348f, 160f))
        val close = Offset(334f, 82f)
        downloads.placed(card)
        assertFalse(overlays.exposesButton(Offset(326f, 82f), clip)) // between the two Cancels
        assertFalse(overlays.exposesButton(close, clip))
        card.bounds = Rect(300f, 22f, 348f, 160f)
        downloads.placed(card)
        assertTrue(overlays.exposes(listOf(Rect(12f, 55f, 140f, 73f)), clip, Offset.Zero))
        assertFalse(overlays.exposesButton(close, clip))
        assertTrue(overlays.exposesButton(Offset(190f, 82f), clip)) // Turn off
        downloads.dispose()
        assertTrue(overlays.exposesButton(close, clip))
        assertFalse(overlays.exposesButton(close, Rect(0f, 0f, 360f, 48f)))
    }

    @Test fun drawnAndStillVisible() {
        val queue = mutableListOf<Runnable>()
        var visible = false
        var shown = 0
        val check = NoticeDraw({ visible }) { shown++ }
        fun draw() = check.drawn(queue::add)
        draw()
        assertTrue(queue.isEmpty())
        visible = true
        assertEquals(0, shown)
        draw()
        draw()
        visible = false  // lost focus or scrolled out before the posted check
        queue.single().run()
        queue.clear()
        assertEquals(0, shown)
        visible = true
        draw()
        queue.removeAt(0).run()
        draw()
        assertTrue(queue.isEmpty())
        assertEquals(1, shown)
    }

    @Test fun replacementCannotInheritAPendingDraw() {
        val queue = mutableListOf<Runnable>()
        val shown = mutableListOf<String>()
        val old = NoticeDraw({ true }) { shown.add("old") }
        old.drawn(queue::add)
        old.dispose()
        val next = NoticeDraw({ true }) { shown.add("new") }
        queue.removeAt(0).run()
        assertTrue(shown.isEmpty())
        next.drawn(queue::add)
        queue.single().run()
        assertEquals(listOf("new"), shown)
    }
}
