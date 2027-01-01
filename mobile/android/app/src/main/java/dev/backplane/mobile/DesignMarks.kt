package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

// What a finger does in a design viewer, and the marks it draws: the same rules as the iPhone's DesignMarks.swift. Pure: no Android (DesignMarksTest.kt).

/** What one finger does. Two fingers move and zoom the view in every one of them. */
data class ViewerMode(val id: String, val tool: MarkTool? = null) {
    companion object {
        val MOVE = ViewerMode("move"); val SELECT = ViewerMode("select")
        fun of(t: MarkTool) = ViewerMode(t.wire.lowercase(Locale.ROOT), t)
        fun main(selects: Boolean, marks: Boolean): List<ViewerMode> =
            listOf(MOVE) + (if (selects) listOf(SELECT) else emptyList()) + (if (marks) listOf(of(MarkTool.TEXT), of(MarkTool.BOX), of(MarkTool.ARROW)) else emptyList())
        val more = listOf(of(MarkTool.PEN), of(MarkTool.PIN), of(MarkTool.ZONE))
    }
}

enum class MarkTool(val wire: String) { PEN("Pen"), ARROW("Arrow"), PIN("Pin"), BOX("Box"), ZONE("Polygon"), TEXT("Text") }

data class Pt(val x: Float, val y: Float) {
    operator fun plus(o: Pt) = Pt(x + o.x, y + o.y)
}
data class MarkRect(val l: Float, val t: Float, val r: Float, val b: Float) {
    val w get() = r - l
    val h get() = b - t
    fun has(p: Pt, by: Float = 0f) = p.x >= l - by && p.x <= r + by && p.y >= t - by && p.y <= b + by
}

/** The camera in dp: a plot's µm times `scale`, plus the offset. */
data class MarkView(val w: Float, val h: Float, val offX: Float, val offY: Float, val scale: Float) {
    fun mm(p: Pt) = Pt((p.x - offX) / (scale * 1000), (p.y - offY) / (scale * 1000))
    fun screen(p: Pt) = Pt(p.x * scale * 1000 + offX, p.y * scale * 1000 + offY)
}

/** One mark in design mm. On a model it has an `anchor` (µm), the place it is about, and its points are mm from there in the plane of the screen. */
data class DesignMark(val tool: MarkTool, val points: List<Pt>, val label: String = "", val letter: Float = 0f, val anchor: List<Float>? = null) {
    /** Drag a diagonal for a rectangular keepout, or trace the boundary for a freeform one. */
    fun completed(): DesignMark? {
        val a = points.firstOrNull() ?: return null
        val b = points.last()
        return when (tool) {
            MarkTool.ARROW -> takeIf { a != b }
            MarkTool.BOX, MarkTool.TEXT -> takeIf { a.x != b.x && a.y != b.y }
            MarkTool.ZONE -> {
                val dx = b.x - a.x; val dy = b.y - a.y; val tolerance = (dx * dx + dy * dy) * 0.04f
                if (points.any { abs((it.x - a.x) * dy - (it.y - a.y) * dx) > tolerance } || (a == b && points.size > 3)) this
                else if (dx == 0f || dy == 0f) null else copy(points = listOf(a, Pt(b.x, a.y), b, Pt(a.x, b.y)))
            }
            else -> this
        }
    }
    val intent get() = if (tool == MarkTool.ZONE) "Keepout" else "Issue"
    val color get() = if (tool == MarkTool.ZONE) 0xffaa22 else 0xff465a
    val bounds: MarkRect get() = MarkRect(points.minOf { it.x }, points.minOf { it.y }, points.maxOf { it.x }, points.maxOf { it.y })
    fun shifted(d: Pt) = copy(points = points.map { it + d })
    fun json(): JSONObject = JSONObject().put("tool", tool.wire).put("intent", intent).put("color", color).put("stroke_px", 2.6)
        .put("points", JSONArray(points.map { JSONArray(listOf(it.x.toDouble(), it.y.toDouble())) })).apply { if (tool == MarkTool.TEXT) put("text_mm", letter.toDouble()) }
}

/** What a finger took hold of: a mark, or one of its handles. */
data class MarkGrip(val mark: Int, val handle: Int = -1)

object MarkTouch {
    const val HANDLE = 26f
    const val LINE = 16f
    /** Less than this is a tap. */
    const val SLOP = 8f
    /** The letters of a new text box, in dp. */
    const val LETTERS = 17f

    fun handles(m: DesignMark, v: MarkView): List<Pt> {
        if (m.points.size < 2) return emptyList()
        val a = v.screen(m.points[0]); val b = v.screen(m.points[1])
        return when (m.tool) {
            MarkTool.ARROW -> listOf(a, b)
            MarkTool.BOX -> listOf(a, Pt(b.x, a.y), b, Pt(a.x, b.y))
            MarkTool.TEXT -> listOf(Pt(max(a.x, b.x), (a.y + b.y) / 2))
            else -> emptyList()
        }
    }
    /** Where the small bar of a mark stands: over it, else under it, else inside the view's end. Never on its handles, nor on the page's own buttons ([top] and [bottom]). */
    fun barY(r: MarkRect, h: Float, top: Float, bottom: Float): Float =
        if (r.t - h - 22 >= top) r.t - h - 22 else if (r.b + 22 + h <= bottom) r.b + 22 else maxOf(top, bottom - h)
    fun rect(m: DesignMark, v: MarkView): MarkRect {
        val b = m.bounds; val p = v.screen(Pt(b.l, b.t)); val q = v.screen(Pt(b.r, b.b))
        return MarkRect(p.x, p.y, q.x, q.y)
    }
    private fun far(p: Pt, a: Pt, b: Pt): Float {
        val dx = b.x - a.x; val dy = b.y - a.y; val l = dx * dx + dy * dy
        val t = if (l == 0f) 0f else (((p.x - a.x) * dx + (p.y - a.y) * dy) / l).coerceIn(0f, 1f)
        return hypot(p.x - a.x - t * dx, p.y - a.y - t * dy)
    }
    private fun touches(p: Pt, m: DesignMark, v: MarkView): Boolean = when (m.tool) {
        MarkTool.PIN -> v.screen(m.points[0]).let { hypot(p.x - it.x, p.y - it.y) <= 24f }
        MarkTool.BOX, MarkTool.TEXT, MarkTool.ZONE -> rect(m, v).has(p, LINE)
        else -> m.points.map(v::screen).let { s -> if (s.size == 1) hypot(p.x - s[0].x, p.y - s[0].y) <= LINE else s.zipWithNext().any { (a, b) -> far(p, a, b) <= LINE } }
    }
    /** What is under a finger: the mark in hand first (its handles, then itself), then the smallest of the others. A small mark's handles give way in its middle. */
    fun grip(p: Pt, marks: List<DesignMark>, selected: Int, only: Boolean = false, lens: (DesignMark) -> MarkView?): MarkGrip? {
        marks.getOrNull(selected)?.let { m ->
            val v = lens(m) ?: return@let
            val hs = handles(m, v)
            hs.withIndex().minByOrNull { (_, h) -> hypot(p.x - h.x, p.y - h.y) }?.let { (i, h) ->
                val r = rect(m, v)
                val size = when (m.tool) { MarkTool.ARROW -> hypot(r.w, r.h); MarkTool.TEXT -> r.w; else -> min(r.w, r.h) }
                val inside = if (m.tool == MarkTool.ARROW) far(p, hs[0], hs[1]) < LINE / 2 else r.has(p)
                if (hypot(p.x - h.x, p.y - h.y) <= if (inside) min(HANDLE, size * 0.33f) else HANDLE) return MarkGrip(selected, i)
            }
            if (touches(p, m, v)) return MarkGrip(selected)
        }
        if (only) return null
        return marks.indices.filter { i -> i != selected && lens(marks[i])?.let { touches(p, marks[i], it) } == true }
            .sortedDescending().minByOrNull { marks[it].bounds.let { b -> b.w * b.h } }?.let { MarkGrip(it) }
    }

    fun dragged(m: DesignMark, g: MarkGrip, dx: Float, dy: Float, v: MarkView): DesignMark {
        val d = Pt(dx / (v.scale * 1000), dy / (v.scale * 1000))
        val h = g.handle
        if (h < 0) return m.shifted(d)
        val (a, b) = m.points
        return when (m.tool) {
            MarkTool.ARROW -> m.copy(points = if (h == 0) listOf(a + d, b) else listOf(a, b + d))
            MarkTool.BOX -> m.copy(points = listOf(
                Pt(a.x + if (h == 0 || h == 3) d.x else 0f, a.y + if (h == 0 || h == 1) d.y else 0f),
                Pt(b.x + if (h == 1 || h == 2) d.x else 0f, b.y + if (h == 2 || h == 3) d.y else 0f)))
            MarkTool.TEXT -> m.copy(points = listOf(a, Pt(max(a.x + 48 / (v.scale * 1000), b.x + d.x), b.y)))
            else -> m
        }
    }

    /** A tap with a tool: a mark of a good size for a thumb, all of it in the view, then changed with its handles. */
    fun placed(tool: MarkTool, p: Pt, v: MarkView): DesignMark {
        fun mark(x0: Float, y0: Float, w0: Float, h0: Float): DesignMark {
            val w = min(w0, v.w - 24); val h = min(h0, v.h - 24)
            val x = min(max(x0, 12f), v.w - 12 - w); val y = min(max(y0, 12f), v.h - 12 - h)
            return DesignMark(tool, listOf(v.mm(Pt(x, y)), v.mm(Pt(x + w, y + h))))
        }
        return when (tool) {
            MarkTool.PIN, MarkTool.PEN -> DesignMark(tool, listOf(v.mm(p)))
            MarkTool.BOX -> mark(p.x - 60, p.y - 40, 120f, 80f)
            MarkTool.ZONE -> mark(p.x - 60, p.y - 40, 120f, 80f).let { it.completed() ?: it }
            MarkTool.TEXT -> mark(p.x - 20, p.y - 18, 200f, 36f).copy(letter = LETTERS / (v.scale * 1000))
            MarkTool.ARROW -> DesignMark(tool, listOf(v.mm(Pt(p.x + if (p.x < v.w / 2) 64 else -64, p.y + if (p.y < v.h / 2) 64 else -64)), v.mm(p)))
        }
    }
    /** About another place now: the same picture on the screen, from there. */
    fun anchored(m: DesignMark, old: MarkView, to: List<Float>, new: MarkView) =
        m.copy(points = m.points.map { new.mm(old.screen(it)) }, letter = m.letter * old.scale / new.scale, anchor = to)
    /** The place a mark is about: an arrow's point, a box's middle. */
    fun about(m: DesignMark, v: MarkView): Pt =
        if (m.tool == MarkTool.ARROW || m.tool == MarkTool.PIN) v.screen(m.points.last()) else rect(m, v).let { Pt((it.l + it.r) / 2, (it.t + it.b) / 2) }
}

/** The marks of one file, the one in hand (-1: none), and the steps back. Each change gives a new book. */
data class MarkBook(val marks: List<DesignMark> = emptyList(), val selected: Int = -1, private val past: List<List<DesignMark>> = emptyList()) {
    val used get() = marks.sumOf { it.points.size }
    val full get() = marks.size >= MOST || used >= MOST_POINTS
    val canUndo get() = past.isNotEmpty()
    private fun step() = (past + listOf(marks)).takeLast(100)
    private fun with(i: Int, m: DesignMark) = marks.mapIndexed { k, old -> if (k == i) m else old }
    fun add(m: DesignMark) = if (marks.size >= MOST || used + m.points.size > MOST_POINTS) this else MarkBook(marks + m, marks.size, step())
    fun set(i: Int, m: DesignMark) = if (i !in marks.indices || marks[i] == m) this else copy(marks = with(i, m), past = step())
    /** While a finger drags: no step yet. */
    fun drag(i: Int, m: DesignMark) = if (i !in marks.indices) this else copy(marks = with(i, m))
    /** All of the typing is one step back. */
    fun write(i: Int, m: DesignMark, first: Boolean) = if (i !in marks.indices || marks[i] == m) this else copy(marks = with(i, m), past = if (first) step() else past)
    fun remove(i: Int) = if (i !in marks.indices) this else MarkBook(marks.filterIndexed { k, _ -> k != i }, -1, step())
    /** A text box left without a word is taken away, and placing it was no step. */
    fun dropEmpty(i: Int): MarkBook {
        val m = marks.getOrNull(i) ?: return this
        if (m.tool != MarkTool.TEXT || m.label.isNotBlank()) return this
        val left = marks.filterIndexed { k, _ -> k != i }
        return MarkBook(left, -1, if (past.lastOrNull() == left) past.dropLast(1) else past)
    }
    fun clear() = if (marks.isEmpty()) this else MarkBook(emptyList(), -1, step())
    fun undo() = if (past.isEmpty()) this else MarkBook(past.last(), -1, past.dropLast(1))
    fun select(i: Int) = copy(selected = i)
    companion object { const val MOST = 99; const val MOST_POINTS = 8192 }
}

object MarkupWords {
    fun number(v: Float): String = String.format(Locale.ROOT, "%.2f", v).let { if (it == "-0.00") "0.00" else it }
    private fun line(s: String) = s.map { if (it == '\n' || it == '\r' || it == '\t') ' ' else if (it == '[') '(' else if (it == ']') ')' else it }.joinToString("")
    fun clipped(s: String, bytes: Int): String {
        if (s.toByteArray().size <= bytes) return s
        val out = StringBuilder(); var n = 0; var i = 0
        while (i < s.length) { val c = s.codePointAt(i); val t = String(Character.toChars(c)); n += t.toByteArray().size; if (n > bytes) break; out.append(t); i += t.length }
        return out.toString()
    }
    /** An older hub knows no text box: it gets a box with the first words, and all of them in the note. */
    fun plain(marks: List<DesignMark>, note: String): Pair<List<DesignMark>, String> {
        val extra = marks.mapIndexedNotNull { i, m -> if (m.tool == MarkTool.TEXT) "${i + 1}. " + line(m.label) else null }
        return marks.map { if (it.tool == MarkTool.TEXT) DesignMark(MarkTool.BOX, it.points, clipped(it.label, 200)) else it } to (listOf(note) + extra).filter { it.isNotEmpty() }.joinToString("\n")
    }
    fun block(marks: List<DesignMark>, view: String, file: String): String {
        val names = mapOf(MarkTool.PEN to "drawing", MarkTool.ARROW to "arrow", MarkTool.PIN to "pin", MarkTool.BOX to "box", MarkTool.ZONE to "keepout area", MarkTool.TEXT to "text")
        return (listOf("[markup: $view${if (file.isEmpty()) "" else " " + line(file)}, in the picture]") + marks.mapIndexed { i, m ->
            val a = m.anchor; val b = m.bounds
            val at = if (a != null) "at model ${a.joinToString(", ") { number(it / 1000) }} mm"
                else if (m.tool == MarkTool.ARROW || m.tool == MarkTool.PIN) m.points.last().let { "at ${number(it.x)}, ${number(it.y)} mm" }
                else "${number(b.l)},${number(b.t)} → ${number(b.r)},${number(b.b)} mm"
            "${i + 1}. ${names[m.tool]} $at${if (m.label.isEmpty()) "" else ": " + line(m.label)}"
        }).joinToString("\n")
    }
}

/** Where a line of sight meets a model's triangles (x y z nx ny nz per vertex, three vertices each). */
object MeshRay {
    fun hit(v: FloatArray, o: FloatArray, d: FloatArray, skip: List<IntRange> = emptyList()): Float? {
        var best = Float.MAX_VALUE
        var i = 0; val n = v.size / 6
        while (i + 2 < n) {
            val gap = skip.firstOrNull { i in it }
            if (gap != null) { i = max(gap.last + 1, i + 3); continue }
            val k = i * 6; i += 3
            val px = v[k]; val py = v[k + 1]; val pz = v[k + 2]
            val ex = v[k + 6] - px; val ey = v[k + 7] - py; val ez = v[k + 8] - pz
            val fx = v[k + 12] - px; val fy = v[k + 13] - py; val fz = v[k + 14] - pz
            val qx = d[1] * fz - d[2] * fy; val qy = d[2] * fx - d[0] * fz; val qz = d[0] * fy - d[1] * fx
            val det = ex * qx + ey * qy + ez * qz
            if (abs(det) < 1e-9f) continue
            val sx = o[0] - px; val sy = o[1] - py; val sz = o[2] - pz
            val u = (sx * qx + sy * qy + sz * qz) / det
            if (u < 0 || u > 1) continue
            val rx = sy * ez - sz * ey; val ry = sz * ex - sx * ez; val rz = sx * ey - sy * ex
            val w = (d[0] * rx + d[1] * ry + d[2] * rz) / det
            if (w < 0 || u + w > 1) continue
            val t = (fx * rx + fy * ry + fz * rz) / det
            if (t > 0 && t < best) best = t
        }
        return best.takeIf { it < Float.MAX_VALUE }
    }
}
