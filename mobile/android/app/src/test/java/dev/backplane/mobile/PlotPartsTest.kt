package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder

class PlotPartsTest {
    @Test fun schematicNotesAndOutlinesKeepExplicitColors() {
        for (layer in listOf(4L, 5L)) {
            val wire = mapOf("l" to layer, "m" to 1L, "w" to 200L, "c" to 0xff8000L, "a" to 128L)
            assertTrue(!PlotChunk.decode(wire).own)
            val stroke = PlotChunk.decode(wire + ("own" to 1L))
            assertTrue(stroke.own)
            assertEquals(0xff8000, stroke.color)
            assertEquals(128 / 255f, stroke.alpha, 0f)
        }
    }

    // one triangle (0,0,0) (1,0,0) (0,1,0), colour 5, as the hub writes a mesh
    private val tri = byteArrayOf(5, 0, 0, 0, 2, 0, 0, 1, 2, 0)
    private fun at(vararg m: FloatArray): ByteArray {
        val b = ByteBuffer.allocate(48 * m.size).order(ByteOrder.LITTLE_ENDIAN)
        for (a in m) for (x in a) b.putFloat(x)
        return b.array()
    }
    // x' = 2x + tx, y' = y + ty, z' = z + tz
    private fun place(tx: Float, ty: Float, tz: Float) = floatArrayOf(2f, 0f, 0f, tx, 0f, 1f, 0f, ty, 0f, 0f, 1f, tz)

    @Test fun anInstanceIsPlacedByItsAffineBeforeTheScale() {
        val m = PlotMesh.decodePart(1, tri, at(place(100f, 200f, 300f)))
        assertEquals(3, m.colors.size)
        // the integers are placed, then 10 µm each
        assertEquals(listOf(1000f, 2000f, 3000f), m.verts.slice(0..2))
        assertEquals(listOf(1020f, 2000f, 3000f), m.verts.slice(6..8))
        assertEquals(listOf(1000f, 2010f, 3000f), m.verts.slice(12..14))
        assertEquals(listOf(5, 5, 5), m.colors.toList())
        // the normal is the placed triangle's (+z)
        assertEquals(1f, m.verts[17], 1e-4f)
    }

    @Test fun badBytesAreRefused() {
        for ((n, b, a) in listOf(Triple(0, tri, at(place(0f, 0f, 0f))), Triple(1, tri, ByteArray(47)), Triple(1, tri, ByteArray(0)),
            Triple(1, tri.copyOf(9), at(place(0f, 0f, 0f))), Triple(1, tri + byteArrayOf(0), at(place(0f, 0f, 0f))),
            Triple(1, tri, at(place(Float.NaN, 0f, 0f))))) {
            try { PlotMesh.decodePart(n, b, a); fail("accepted n=$n") } catch (_: IllegalArgumentException) {}
        }
    }

    @Test fun aPartFramesCborDecodesToTheFieldsTheStoreReads() {
        // {1:"plot", 31:key, "part":id, "n":1, "mesh":bytes, "at":bytes, "refs":["R1"], "done":1}
        val out = java.io.ByteArrayOutputStream()
        fun text(s: String) { val b = s.toByteArray(); out.write(0x60 + b.size); out.write(b) }
        fun bytes(b: ByteArray) { out.write(0x40 + b.size); out.write(b) }
        val a = at(place(0f, 0f, 0f))
        out.write(0xA8); out.write(1); text("plot"); out.write(0x18); out.write(31); text("2|/b|")
        text("part"); text("0123456789abcdef"); text("n"); out.write(1); text("mesh"); bytes(tri)
        text("at"); out.write(0x58); out.write(a.size); out.write(a)
        text("refs"); out.write(0x81); text("R1"); text("done"); out.write(1)
        @Suppress("UNCHECKED_CAST") val o = Cbor.decode(out.toByteArray()) as Map<String, Any?>
        assertEquals("2|/b|", o["key"])
        assertTrue(PlotStore.isPlot(out.toByteArray()))
        val m = PlotMesh.decodePart((o["n"] as Long).toInt(), o["mesh"] as ByteArray, o["at"] as ByteArray)
        assertEquals(3, m.colors.size)
    }

    // A STEP's streamed frame as the hub sends it: three equal boxes once with their three places, and the same three written out.
    private val placed = "qQFkcGxvdBgfZTJ8L2J8ZHBhcnRlc3RlcDFhbgxkbWVzaFivg5DoBAAAoAYA1wSfBgDYBAAAAACgBgDXBAAAAJ8GAJAD2ASgBgAAnwYA1wQAAADYBKAGANcEnwYAAKAGAADYBACPAwCfBpADAAAAAACgBo8DAAAAAJ8GAJAD1wSgBgAAnwaP" +
        "AwAAAJADAKAGjwMAnwYAAKAGAJADAJ8GjwPYBAAA1wQAAJADAAAA2AQAjwMAAACQA9cEoAaPAwAAANgEAACQA9cEAI8D2AQAkAMAAGJhdFiQAACAPwAAAIAAAAAAAAAAAAAAAIAAAIA/AAAAgAAAAIAAAAAAAAAAgAAAgD8AAAAAZjp+P2bv" +
        "xT2Krog9AAB6RPVLyr0To34/36bwPAAAAICzI4K9zX4SvYpRfz8AAAAAWvB4P2xHQj4l7wo+AAD6RDj4Sr6AkXo/TLBUPQAAAIDly/u98nyevcBIfT8AAAAAZHJlZnOAZGRvbmUDZWZhY2VzRgICAgICAg=="
    private val flat = "qQFkcGxvdBgfZTJ8L2J8ZHBhcnRlc3RlcDFhbhgkZG1lc2hZAgqDkOgEAACgBgDXBJ8GANgEAAAAAKAGANcEAAAAnwYAkAPYBKAGAACfBgDXBAAAANgEoAYA1wSfBgAAoAYAANgEAI8DAJ8GkAMAAAAAAKAGjwMAAAAAnwYAkAPXBKAGAACf" +
        "Bo8DAAAAkAMAoAaPAwCfBgAAoAYAkAMAnwaPA9gEAADXBAAAkAMAAADYBACPAwAAAJAD1wSgBo8DAAAA2AQAAJAD1wQAjwPYBACQAwAAAPYMGAFv6wSHBjrUBBUANhieBjnVBBY1FZ0GAPwDxATuBTMXnQY50wQWAG7sBIgGbesEhwY0GJ4G" +
        "ADrUBBXBAxCDBo4DJxkANBieBosDKBo1F50GAIgD4wSaBjMXnQaNAygaAMIDD4QGwQMQgwY2Fp4GANgCPbcG0wL8BAQ50wQWAI4DJxk61AQVjQMoGgCIA+MEmgaLAyYaOtYEFQDSAvsEA9EC/AQEjAMnGQD6DDoU3QH1BOkFcswELQBsKpgG" +
        "ccsELmsplwYA5ASmBLgFbSmXBm/JBDAA3gH0BOgF3QHzBOcFbCiWBgByzAQt8QMm5QWEA08xAG4qmAaFA1AyaymXBgCAA/EElAZrJ5UGhQNOMADyAyXmBfEDJuUFbCqYBgCaAnfHBpMCmgUCccsELgCGA00vcMoEL4MDUDIAgAPxBJQGhQNQ" +
        "MnLMBC0AlAKbBQOTApwFBIYDTzFiYXRYMAAAgD8AAAAAAAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAAAAAAIA/AAAAAGRyZWZzgGRkb25lA2VmYWNlc1ICAgICAgICAgICAgICAgICAgI="

    @Test fun aStepsEqualSolidsStandWhereTheFlatFrameHasThem() {
        @Suppress("UNCHECKED_CAST") fun read(s: String) = Cbor.decode(java.util.Base64.getDecoder().decode(s)) as Map<String, Any?>
        fun mesh(o: Map<String, Any?>) = PlotMesh.decodePart((o["n"] as Long).toInt(), o["mesh"] as ByteArray, o["at"] as ByteArray)
        val (a, b) = read(placed) to read(flat)
        assertEquals("12 triangles, 144 bytes", "${a["n"]} triangles, ${(a["at"] as ByteArray).size} bytes")
        assertEquals("36 triangles, 48 bytes", "${b["n"]} triangles, ${(b["at"] as ByteArray).size} bytes")
        val (m, w) = mesh(a) to mesh(b)
        assertEquals(108, m.colors.size)
        assertEquals(w.colors.toList(), m.colors.toList())
        // the flat frame's corners are rounded to 10 µm, so a placed one is within half of that
        for (i in w.verts.indices) assertEquals("float $i", w.verts[i], m.verts[i], if (i % 6 < 3) 5.1f else 0.01f)
    }
}
