package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

// The desktop pad's tests (native/gpui/src/screens/pad.rs), on the phone's model.
class DataPadTest {
    private fun drag(p: DataPad, a: Pair<Float, Float>, b: Pair<Float, Float>): Boolean {
        p.down(a.first, a.second)
        for (i in 1..6) { val t = i / 6f; p.moved(a.first + (b.first - a.first) * t, a.second + (b.second - a.second) * t) }
        return p.up()
    }
    private fun pad(t: PadTool) = DataPad().also { it.setTool(t) }
    private fun box(p: DataPad, i: Int) = p.items[i] as PadItem.Box

    @Test fun deleteRemovesTheSelectionAndWithNoneClearsThePaperAndUndoBringsEitherBack() {
        val p = pad(PadTool.Boxes); drag(p, 100f to 100f, 300f to 250f); drag(p, 400f to 100f, 600f to 300f)
        assertEquals("a new box is picked", 1, p.picked)
        p.delete(); assertEquals(1, p.items.size); assertNull(p.picked)
        p.undo(); assertEquals(2, p.items.size)
        p.delete(); assertTrue("nothing picked: the paper clears", p.isEmpty)
        p.undo(); assertEquals(2, p.items.size)
    }
    @Test fun aStrokeCanBePickedMovedAndDeleted() {
        val p = DataPad(); drag(p, 100f to 100f, 200f to 100f); p.setTool(PadTool.Boxes)
        drag(p, 150f to 100f, 150f to 150f); assertEquals(PadPt(100f, 150f), (p.items[0] as PadItem.Stroke).pts[0])
        assertEquals(0, p.picked); p.delete(); assertTrue(p.isEmpty)
    }
    @Test fun theEraserCutsAStrokeAndTakesABoxAndOneSweepIsOneUndo() {
        val p = DataPad(); drag(p, 100f to 100f, 500f to 100f)
        p.setTool(PadTool.Eraser); drag(p, 300f to 50f, 300f to 150f)
        assertEquals("cut in two", 2, p.items.size)
        val xs = p.items.flatMap { (it as PadItem.Stroke).pts.map { q -> q.x } }
        assertTrue(xs.none { abs(it - 300f) <= 12f } && xs.any { it < 290f } && xs.any { it > 310f })
        p.undo(); assertEquals(1, p.items.size)
        p.setTool(PadTool.Boxes); drag(p, 600f to 300f, 800f to 500f); p.setTool(PadTool.Eraser); drag(p, 700f to 400f, 710f to 400f)
        assertEquals("the box is gone", 1, p.items.size)
    }
}
