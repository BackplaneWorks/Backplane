package dev.backplane.mobile

import androidx.compose.ui.geometry.Rect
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
