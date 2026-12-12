package dev.backplane.mobile

import androidx.compose.ui.graphics.GraphicsLayerScope
import androidx.compose.ui.layout.*
import androidx.compose.ui.unit.*
import org.junit.Assert.*
import org.junit.Test
import kotlin.math.roundToInt

/** Run the real measure and placement policy with recorded line boxes and synthetic panel contents. */
class ThreadLayoutTest {
    private class Screen(override val density: Float, override val fontScale: Float) : MeasureScope {
        override val layoutDirection = LayoutDirection.Ltr
        private val placed = mutableMapOf<String, IntRect>()

        private inner class Child(val name: String, val height: Int, val width: Int = Int.MAX_VALUE) : Measurable {
            override val parentData = null
            override fun minIntrinsicHeight(width: Int) = height
            override fun maxIntrinsicHeight(width: Int) = height
            override fun minIntrinsicWidth(height: Int) = width
            override fun maxIntrinsicWidth(height: Int) = width
            override fun measure(constraints: Constraints) = object : Placeable() {
                init {
                    measuredSize = constraints.constrain(IntSize(this@Child.width, this@Child.height))
                }
                override fun get(alignmentLine: AlignmentLine) = AlignmentLine.Unspecified
                override fun placeAt(position: IntOffset, zIndex: Float, layerBlock: (GraphicsLayerScope.() -> Unit)?) {
                    placed[name] = IntRect(position, measuredSize)
                }
            }
        }

        fun check(w: Int, h: Int, mentions: Int = 0, queued: Boolean = false, file: Boolean = false,
                  recording: Boolean = false, notice: Boolean = false, refusal: Boolean = false, lines: Int = 1) {
            placed.clear()
            val target = 48.dp.roundToPx()
            val line = (24 * density * fontScale).roundToInt()
            val header = maxOf(target, (36 * density * fontScale).roundToInt() + 4.dp.roundToPx()) +
                34.dp.roundToPx() + if (notice) line + 13.dp.roundToPx() else 0
            val queue = if (queued) line + target + 10.dp.roundToPx() else 0
            val panels = mentions * maxOf(target, line) + queue + if (refusal) line else 0
            val children = listOf(
                Child("header", header), Child("history", 0), Child("panels", panels),
                Child("file + reply", if (file) target else 0, if (file) w else 0),
                Child("record / undo", if (recording) target else 0, if (recording) w else 0),
                Child("draft", maxOf(target, (19 * density * fontScale * lines).roundToInt() + 20.dp.roundToPx())),
                Child("usage", target), Child("tools", target), Child("send", target, 72.dp.roundToPx()),
            )
            with(threadMeasurePolicy) { measure(children, Constraints.fixed(w, h)).placeChildren() }
            val visible = placed.filterValues { !it.isEmpty }
            for ((name, r) in visible) {
                for ((other, s) in visible) if (name != other) assertFalse("$name overlaps $other in $placed", r.overlaps(s))
            }
            if (file) {
                // Reply and the attachment viewport split the row equally. Each needs two actions.
                val half = placed.getValue("file + reply").width / 2
                assertTrue("Jump, dismiss, play and remove in $placed", half >= 2 * target)
                if (h >= 3 * target && w <= 411.dp.roundToPx()) {
                    assertTrue("Room for the attachment count as well in $placed", half >= 2 * target + 32.dp.roundToPx())
                }
            }
            if (recording) {
                // Stop and Undo / Keep talking, the status dot and two gaps.
                val buttons = 2 * target + 8.dp.roundToPx() + 2 * 4.dp.roundToPx()
                val voice = placed.getValue("record / undo")
                assertTrue("Voice controls in $placed", voice.width >= buttons)
                if (!file && h >= 3 * target && w <= 411.dp.roundToPx()) {
                    assertEquals("Unshared countdown row", w - 2 * 12.dp.roundToPx(), voice.width)
                }
            }
            if (queued) {
                val panel = placed.getValue("panels")
                assertTrue("Queue button and padding in $placed", panel.width >= target + 2 * 12.dp.roundToPx())
            }
            if ((file || recording) && h < 2 * target) {
                assertFalse("Send covering an outgoing item during resize", "send" in placed)
                for (key in listOf("draft", "tools", "usage")) {
                    assertTrue("$key moved over pinned controls in $placed", placed.getValue(key).top >= target)
                }
                return
            }
            if (!file && !recording && (mentions == 2 || queued)) {
                assertEquals("Both suggestions or the full offline row", panels, placed.getValue("panels").height)
            }
            val required = mutableListOf("draft", "send", "usage", "tools")
            if (file) required.add("file + reply")
            if (recording) required.add("record / undo")
            if (queued || mentions > 0) required.add("panels")
            for (key in required) {
                val r = placed.getValue(key)
                assertTrue("$key too small in $placed", r.width >= target && r.height >= target)
            }
            for ((name, r) in visible) {
                assertTrue("$name outside ${w}x$h in $placed", r.left >= 0 && r.top >= 0 && r.right <= w && r.bottom <= h)
            }
            if (mentions == 0 && !queued && !file && !recording && !notice && lines == 1) {
                assertEquals(header, placed.getValue("header").height)
                assertTrue(placed.getValue("history").height > 0)
                assertTrue(placed.getValue("usage").bottom <= placed.getValue("send").top)
            }
        }
    }

    @Test fun smallWithKeyboard() {
        // 360x640 at 160 dpi. Content starts at 51px, LatinIME at 329px.
        val screen = Screen(1f, 1.3f)
        for (height in listOf(278, 541, 278)) {
            screen.check(360, height)
            screen.check(360, height, mentions = 2)
            screen.check(360, height, queued = true)
            screen.check(360, height, file = true, notice = true)
            screen.check(360, height, file = true, recording = true, refusal = true)
        }
    }

    @Test fun crowdedAndLandscape() {
        for (scale in listOf(1f, 1.3f, 2f)) {
            val screen = Screen(1f, scale)
            for ((w, h) in listOf(320 to 212, 360 to 278, 640 to 112, 640 to 168, 640 to 278, 800 to 480)) {
                screen.check(w, h, mentions = 5, queued = true, file = true, recording = true, notice = true, refusal = true, lines = 6)
            }
        }
    }

    @Test fun insetTransition() {
        val screen = Screen(1f, 1.3f)
        for (height in listOf(112, 95, 96, 168)) screen.check(592, height, file = true, recording = true, queued = true)
    }

    @Test fun narrowReplyAndVideo() {
        for (density in listOf(1f, 1.5f, 2.625f, 3f)) {
            val screen = Screen(density, 1.3f)
            val target = (48 * density).roundToInt()
            for (width in listOf(320, 360, 407, 408, 411)) {
                val w = (width * density).roundToInt()
                for (h in listOf((168 * density).roundToInt(), 2 * target, 3 * target - 1, 3 * target, 4 * target)) {
                    screen.check(w, h, file = true)
                    screen.check(w, h, recording = true, queued = true)
                    screen.check(w, h, mentions = 2, queued = true, file = true, recording = true)
                }
            }
        }
    }

    @Test fun resizeWithPinnedActions() {
        val screen = Screen(1f, 1.3f)
        for (w in listOf(592, 360, 320)) for (h in listOf(96, 95, 80, 48, 96)) {
            screen.check(w, h, file = true)
            screen.check(w, h, recording = true)
            screen.check(w, h, file = true, recording = true, queued = true)
        }
    }

    @Test fun regularWithKeyboard() {
        val screen = Screen(420f / 160, 1f)
        screen.check(1079, 1439 - 188)
        screen.check(1079, 1439 - 188, mentions = 2, queued = true, file = true, recording = true, lines = 6)
    }
}
