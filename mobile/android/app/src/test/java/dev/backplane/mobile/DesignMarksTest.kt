package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

/** The viewer's modes, and marks placed, held, dragged, typed and undone the way a thumb does it: the iPhone's DesignMarksTests.swift, same numbers. */
class DesignMarksTest {
    private val view = MarkView(390f, 600f, 10f, 20f, 0.004f) // 4 dp a mm
    private val lens: (DesignMark) -> MarkView? = { view }
    private fun near(a: Float, b: Float, e: Float = 0.01f) = assertTrue("$a is not $b", abs(a - b) < e)
    private fun same(a: MarkRect, l: Float, t: Float, r: Float, b: Float) { near(a.l, l, 0.05f); near(a.t, t, 0.05f); near(a.r, r, 0.05f); near(a.b, b, 0.05f) }

    @Test fun modesInOrder() {
        assertEquals(listOf("move", "select", "text", "box", "arrow"), ViewerMode.main(true, true).map { it.id })
        assertEquals(listOf(ViewerMode.MOVE), ViewerMode.main(false, false))
        assertTrue(ViewerMode.more.all { it.tool != null })
    }

    @Test fun aTapPlacesAMarkOfAThumbsSize() {
        for (p in listOf(Pt(5f, 5f), Pt(385f, 595f), Pt(200f, 300f))) for (t in listOf(MarkTool.BOX, MarkTool.TEXT, MarkTool.ARROW)) {
            val m = MarkTouch.placed(t, p, view); val r = MarkTouch.rect(m, view)
            assertTrue("$t at $p: $r", r.l >= 0 && r.t >= 0 && r.r <= 390 && r.b <= 600)
            assertNotNull(m.completed())
        }
        MarkTouch.placed(MarkTool.ARROW, Pt(200f, 300f), view).let { val tip = view.screen(it.points[1]); near(tip.x, 200f, 0.1f); near(tip.y, 300f, 0.1f) }
        near(MarkTouch.placed(MarkTool.TEXT, Pt(200f, 300f), view).letter * view.scale * 1000, MarkTouch.LETTERS)
    }

    @Test fun grips() {
        val small = MarkTouch.placed(MarkTool.BOX, Pt(200f, 300f), view) // 140..260, 260..340
        val big = small.copy(points = listOf(view.mm(Pt(50f, 100f)), view.mm(Pt(350f, 500f))))
        val marks = listOf(big, small)
        fun at(x: Float, y: Float, selected: Int, only: Boolean = false) = MarkTouch.grip(Pt(x, y), marks, selected, only, lens)
        assertEquals(MarkGrip(1), at(200f, 300f, -1))
        assertEquals(MarkGrip(0), at(60f, 480f, -1))
        assertEquals(MarkGrip(1, 0), at(142f, 262f, 1))
        assertEquals(MarkGrip(1, 2), at(256f, 344f, 1))
        assertEquals(MarkGrip(1), at(200f, 300f, 1))
        assertNull(at(60f, 480f, 1, only = true))
        assertNull(at(20f, 30f, 1))
        val tiny = listOf(small.copy(points = listOf(view.mm(Pt(190f, 290f)), view.mm(Pt(214f, 314f)))))
        assertEquals(MarkGrip(0), MarkTouch.grip(Pt(202f, 302f), tiny, 0, lens = lens))
        assertEquals(MarkGrip(0, 0), MarkTouch.grip(Pt(182f, 282f), tiny, 0, lens = lens))
        assertNull(MarkTouch.grip(Pt(202f, 302f), tiny, 0) { null })
    }

    @Test fun drags() {
        val box = MarkTouch.placed(MarkTool.BOX, Pt(200f, 300f), view)
        fun drag(h: Int, dx: Float, dy: Float, m: DesignMark = box) = MarkTouch.rect(MarkTouch.dragged(m, MarkGrip(0, h), dx, dy, view), view)
        same(drag(-1, 30f, -20f), 170f, 240f, 290f, 320f)
        same(drag(0, -10f, -12f), 130f, 248f, 260f, 340f)
        same(drag(1, 10f, -12f), 140f, 248f, 270f, 340f)
        same(drag(2, 10f, 12f), 140f, 260f, 270f, 352f)
        same(drag(3, -10f, 12f), 130f, 260f, 260f, 352f)
        near(drag(0, -900f, 0f, MarkTouch.placed(MarkTool.TEXT, Pt(200f, 300f), view)).w, 48f, 0.1f)
        val arrow = MarkTouch.placed(MarkTool.ARROW, Pt(200f, 300f), view); val moved = MarkTouch.dragged(arrow, MarkGrip(0, 1), 40f, 0f, view)
        assertEquals(arrow.points[0], moved.points[0]); near(moved.points[1].x - arrow.points[1].x, 10f)
    }

    @Test fun stepsBack() {
        val m = MarkTouch.placed(MarkTool.BOX, Pt(100f, 100f), view); val to = MarkTouch.dragged(m, MarkGrip(0), 50f, 0f, view)
        var b = MarkBook().add(m)
        assertEquals(0, b.selected); assertTrue(b.canUndo)
        for (i in 1..20) b = b.drag(0, MarkTouch.dragged(m, MarkGrip(0), i.toFloat(), 0f, view))
        b = b.drag(0, m).set(0, to).undo(); assertEquals(listOf(m), b.marks)
        b = b.undo(); assertTrue(b.marks.isEmpty()); assertFalse(b.canUndo)
        val text = MarkTouch.placed(MarkTool.TEXT, Pt(100f, 100f), view)
        b = b.add(text).dropEmpty(0); assertTrue(b.marks.isEmpty()); assertFalse(b.canUndo)
        b = b.add(text).write(0, text.copy(label = "a"), true).write(0, text.copy(label = "ab"), false)
        assertEquals("ab", b.marks[0].label)
        b = b.undo(); assertEquals("", b.marks[0].label)
        b = b.remove(0).undo(); assertEquals(1, b.marks.size)
        b = b.clear(); assertTrue(b.marks.isEmpty()); b = b.undo(); assertEquals(1, b.marks.size)
        repeat(200) { b = b.add(m) }
        assertEquals(MarkBook.MOST, b.marks.size); assertTrue(b.full)
    }

    @Test fun onAModel() {
        val far = MarkView(390f, 600f, 100f, 50f, 0.002f); val m = MarkTouch.placed(MarkTool.TEXT, Pt(200f, 300f), view).copy(anchor = listOf(0f, 0f, 0f))
        val n = MarkTouch.anchored(m, view, listOf(1f, 2f, 3f), far); val a = MarkTouch.rect(m, view); val c = MarkTouch.rect(n, far)
        near(a.l, c.l, 0.1f); near(a.b, c.b, 0.1f); assertEquals(listOf(1f, 2f, 3f), n.anchor); near(m.letter * view.scale, n.letter * far.scale, 1e-5f)
        fun tri(z: Float) = floatArrayOf(-5f, -5f, z, 0f, 0f, 1f, 5f, -5f, z, 0f, 0f, 1f, 0f, 8f, z, 0f, 0f, 1f)
        val mesh = tri(20f) + tri(10f); val o = floatArrayOf(0f, 0f, 0f); val up = floatArrayOf(0f, 0f, 1f)
        near(MeshRay.hit(mesh, o, up)!!, 10f); near(MeshRay.hit(mesh, o, up, listOf(3 until 6))!!, 20f)
        assertNull(MeshRay.hit(mesh, o, floatArrayOf(0f, 0f, -1f))); assertNull(MeshRay.hit(floatArrayOf(), o, up))
    }

    @Test fun whatIsSent() {
        val t = DesignMark(MarkTool.TEXT, listOf(Pt(1f, 2f), Pt(30f, 9f)), "Move this [now]\nplease", 2.5f)
        assertEquals("Text", t.json().getString("tool")); assertEquals(2.5, t.json().getDouble("text_mm"), 1e-6)
        val arrow = DesignMark(MarkTool.ARROW, listOf(Pt(0f, 0f), Pt(5f, 6f)))
        val (marks, note) = MarkupWords.plain(listOf(t, arrow), "Look")
        assertEquals(listOf(MarkTool.BOX, MarkTool.ARROW), marks.map { it.tool }); assertEquals("Look\n1. Move this (now) please", note)
        assertEquals("[markup: 3D view main.kicad_pcb, in the picture]\n1. text 1.00,2.00 → 30.00,9.00 mm: Move this (now) please\n2. arrow at model 1.00, -2.50, 0.00 mm: here",
            MarkupWords.block(listOf(t, arrow.copy(label = "here", anchor = listOf(1000f, -2500f, 0f))), "3D view", "main.kicad_pcb"))
    }

    @Test fun theSmallBar() {
        fun y(t: Float, b: Float) = MarkTouch.barY(MarkRect(100f, t, 200f, b), 46f, 56f, 318f)
        assertEquals(listOf(132f, 202f, 272f), listOf(y(200f, 260f), y(100f, 180f), y(109f, 279f)))
    }

    @Test fun aBoxOnABoard() {
        val b = Boxed.plot(JSONObject("""{"refs":["R3","C[5]"],"symbols":["R3"],"labels":[],"nets":["GND"],"matches":[[1,2],[1,2],[3,4]],"truncated":true}"""), "board", "main.kicad_pcb", MarkRect(1f, 2f, 3f, 4f))
        assertEquals(listOf("1,2", "3,4"), b.lit); assertEquals("R3, C[5]", b.title)
        assertEquals("[selection: board main.kicad_pcb]\nrefs: R3, C(5)\nnets: GND\nbox: 1.00,2.00 → 3.00,4.00 mm\n(the list is cut: the box holds more)", b.block)
        assertTrue(Boxed.plot(JSONObject(), "board", "a", MarkRect(0f, 0f, 1f, 1f)).block.endsWith("nothing is in the box"))
    }
}
