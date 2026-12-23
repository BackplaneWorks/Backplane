package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PlotFillPickTest {
    @Test fun windingRetainsHolesAndCancelsInternalChords() {
        // A slit joins the outer boundary to a hole. Test both directions, including
        // points on internal triangle edges and large KiCad board offsets.
        val ring = listOf(
            0f to 0f, 12f to 0f, 12f to 12f, 0f to 12f, 0f to 0f,
            3f to 3f, 3f to 9f, 9f to 9f, 9f to 3f, 3f to 3f, 0f to 0f,
        )
        for ((ox, oy) in listOf(0f to 0f, 150_000f to 150_000f)) {
            val shifted = ring.map { (x, y) -> (x + ox) to (y + oy) }
            for (contour in listOf(shifted, shifted.reversed())) {
                val c = PlotChunk(layer = 0, color = 0, alpha = 1f)
                val pts = FloatArray(contour.size * 2)
                for ((i, pt) in contour.withIndex()) {
                    pts[2 * i] = pt.first
                    pts[2 * i + 1] = pt.second
                }
                val tris = Floats()
                PlotChunk.fill(pts, contour.size, tris)
                c.tris = tris.array()
                val piece = PlotChunk.Piece(
                    info = 0,
                    caps = IntRange.EMPTY,
                    tris = 0 until (c.tris.size / 6),
                    box = floatArrayOf(ox, oy, ox + 12f, oy + 12f),
                )
                for (y in 0 until 12) {
                    for (x in 0 until 12) {
                        val inside = c.distance(piece, ox + x + 0.5f, oy + y + 0.5f) == 0f
                        val expect = x < 3 || x >= 9 || y < 3 || y >= 9
                        assertEquals("cell ($x,$y) at offset ($ox,$oy)", expect, inside)
                    }
                }
                // Also test integer grid points lying directly on internal triangle chords
                val coords = floatArrayOf(1f, 2f, 4f, 5f, 6f, 7f, 8f, 10f, 11f)
                for (y in coords) {
                    for (x in coords) {
                        val inside = c.distance(piece, ox + x, oy + y) == 0f
                        val expect = x < 3f || x > 9f || y < 3f || y > 9f
                        assertEquals("chord point ($x,$y) at offset ($ox,$oy)", expect, inside)
                    }
                }
                // Test exact polygon vertices where two tie-breakers fire at once (perturbed by (+eps, +eps^2)):
                // (0,0) -> inside; (12,0)/(12,12)/(0,12) -> outside;
                // (3,3) -> inside hole -> outside; (9,3)/(9,9)/(3,9) -> inside ring.
                val vertexCases = listOf(
                    Triple(0f, 0f, true), Triple(12f, 0f, false), Triple(12f, 12f, false), Triple(0f, 12f, false),
                    Triple(3f, 3f, false), Triple(9f, 3f, true), Triple(9f, 9f, true), Triple(3f, 9f, true),
                )
                for ((vx, vy, expect) in vertexCases) {
                    val inside = c.distance(piece, ox + vx, oy + vy) == 0f
                    assertEquals("vertex ($vx,$vy) at offset ($ox,$oy)", expect, inside)
                }
            }
        }
    }

    @Test fun plotPickSmallestVisiblePadSkipsHiddenLayers() {
        fun dot(layer: Int, radius: Float): PlotChunk {
            val c = PlotChunk(layer = layer, color = 0, alpha = 1f)
            c.caps = floatArrayOf(0f, 0f, 0f, 0f, radius)
            c.pieces.add(PlotChunk.Piece(info = 7, caps = 0 until 1, tris = IntRange.EMPTY, box = floatArrayOf(-radius, -radius, radius, radius)))
            return c
        }
        val chunks = listOf(dot(0, 200f), dot(1, 50f), dot(2, 50f))
        assertEquals(1 to 7, plotPick(chunks, 0f, 0f, 0f, null) { true })
        assertEquals(0 to 7, plotPick(chunks, 0f, 0f, 0f, null) { it == 0 })
        assertEquals(2 to 7, plotPick(chunks, 0f, 0f, 0f, intArrayOf(2)) { true })
        assertNull(plotPick(chunks, 190f, 190f, 0f, null) { true })
    }
}
