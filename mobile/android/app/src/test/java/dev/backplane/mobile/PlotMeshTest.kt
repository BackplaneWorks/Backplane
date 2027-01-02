package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

class PlotMeshTest {
    // the hub's plot::mesh_id: FNV-1a 64 of the wire bytes; the same values as its test
    @Test fun aModelsIdIsTheHubs() {
        assertEquals("cbf29ce484222325", PlotMesh.id(ByteArray(0)))
        assertEquals("af63dc4c8601ec8c", PlotMesh.id("a".toByteArray()))
    }

    // one triangle as the hub writes it: colour, then nine zigzag deltas
    private fun one(): Map<String, Any?> = mapOf("key" to "2|/r|", "n" to 1L, "box3" to listOf(0L, 0L, 0L, 1L, 1L, 0L), "mesh" to byteArrayOf(5, 0, 0, 0, 2, 0, 0, 1, 2, 0))

    @Test fun aCachedModelReadsBackAsTheWireDid() {
        val dir = kotlin.io.path.createTempDirectory("meshdisk").toFile()
        MeshDisk.dir = dir
        val o = one()
        assertNull(MeshDisk.load("hub|t1|3d|"))
        MeshDisk.save("hub|t1|3d|", "2|/r|", 1, listOf(0L, 0L, 0L, 1L, 1L, 0L), o["mesh"] as ByteArray)
        val back = MeshDisk.load("hub|t1|3d|")
        assertNotNull(back)
        assertEquals("2|/r|", back!!["key"])
        val a = PlotMesh.decode(o); val b = PlotMesh.decode(back)
        assertEquals(a.colors.toList(), b.colors.toList()); assertEquals(a.verts.toList(), b.verts.toList())
        assertNull("another view has its own", MeshDisk.load("hub|t2|3d|"))
        for (i in 0 until 12) MeshDisk.save("hub|t$i|3d|", "k", 1, emptyList(), byteArrayOf(1))
        assertEquals("the newest few are kept", 8, dir.listFiles { f -> f.name.endsWith(".bin") }!!.size)
        dir.deleteRecursively()
    }

    /** A STEP's rough first picture is known by its `level`, offers no bodies to hide, and says that its detail still loads; the model after it does not. */
    @Test fun aRoughPictureIsNotTheModel() {
        val rough = one() + ("level" to 0L)
        assertTrue(PlotStore.isRough(rough)); assertEquals(false, PlotStore.isRough(one())); assertEquals(false, PlotStore.isRough(rough + ("part" to "p1")))
        val r = PlotMesh.decode(rough); val m = PlotMesh.decode(one())
        assertTrue(r.rough); assertEquals(emptyList<MeshBody>(), r.bodies); assertEquals(false, m.rough)
        assertTrue(MeshFrame("k", r, "", 0).detail.isNotEmpty()); assertEquals("no room", MeshFrame("k", r, "no room", 0).detail); assertEquals("", MeshFrame("k", m, "", 0).detail)
    }

    @Test fun closeToAStepItsSolidsThereAreAskedForOnce() {
        val key = "2|/r|/r/lid.STEP"; val box = floatArrayOf(0f, 0f, 0f, 100_000f, 100_000f, 100_000f)
        val m = PlotMesh(FloatArray(0), IntArray(0), box); val rough = PlotMesh(FloatArray(0), IntArray(0), box, rough = true)
        val ask = FinerAsk(); val far = Orbit(floatArrayOf(50_000f, -50_000f, 50_000f), dist = 300_000f); val near = far.copy().also { it.dist = 20_000f }
        assertNull(ask.next(far, m, key, 1f)); assertNull("not of a rough picture", ask.next(near, rough, key, 1f))
        assertNull("a board is as fine as it gets", ask.next(near, m, "2|/r|/r/a.kicad_pcb", 1f))
        val a = ask.next(near, m, key, 1f)!!
        assertEquals(listOf(50f, -50f, 50f), a.take(3)); assertEquals(20f * kotlin.math.tan(35f * Math.PI.toFloat() / 360f) * 1.5f, a[3], 0.01f)
        assertNull("once a place", ask.next(near, m, key, 1f)); assertNull("within it", ask.next(near.copy().also { it.dist = 8_000f }, m, key, 1f))
        assertNotNull("much closer: meshed by what is seen", ask.next(near.copy().also { it.dist = 4_000f }, m, key, 1f))
        assertNotNull("another model", ask.next(near, m, "2|/r|/r/b.step", 1f))
    }

    private fun writeVarint(out: ByteArrayOutputStream, value: Int) {
        var v = value
        while ((v and 0x7F.inv()) != 0) {
            out.write((v and 0x7F) or 0x80)
            v = v ushr 7
        }
        out.write(v)
    }

    private fun zigzag(v: Int): Int = (v shl 1) xor (v shr 31)

    /** Builds a realistic multi-body CAD mesh in exact hub wire format:
     *  `bodyCount` spatially separated tessellated closed boxes (each face subdivided `sub x sub`),
     *  giving `bodyCount * 6 * sub * sub * 2` triangles with sharp 90° edges and coplanar interior faces. */
    private fun buildMultiBodyWire(bodyCount: Int, sub: Int): Pair<Int, ByteArray> {
        val out = ByteArrayOutputStream(bodyCount * 6 * sub * sub * 2 * 14)
        var lastColor = 0
        var px = 0; var py = 0; var pz = 0
        var triCount = 0
        fun emitVert(x: Int, y: Int, z: Int) {
            writeVarint(out, zigzag(x - px)); px = x
            writeVarint(out, zigzag(y - py)); py = y
            writeVarint(out, zigzag(z - pz)); pz = z
        }
        fun emitTri(color: Int, ax: Int, ay: Int, az: Int, bx: Int, by: Int, bz: Int, cx: Int, cy: Int, cz: Int) {
            writeVarint(out, color xor lastColor); lastColor = color
            emitVert(ax, ay, az); emitVert(bx, by, bz); emitVert(cx, cy, cz)
            triCount++
        }
        val palette = intArrayOf(0x3a7ca5, 0xd9a05b, 0x2f6f4e, 0x8f4f6e, 0x6b7280, 0xc05621, 0x4c51bf, 0x2c7a7b)
        val step = 10
        val size = sub * step
        for (b in 0 until bodyCount) {
            val ox = b * (size + 500)
            val oy = 0
            val oz = 0
            val col = palette[b % palette.size]
            for (u in 0 until sub) {
                for (v in 0 until sub) {
                    val u0 = u * step; val u1 = (u + 1) * step
                    val v0 = v * step; val v1 = (v + 1) * step
                    // +Z and -Z faces
                    emitTri(col, ox + u0, oy + v0, oz + size, ox + u1, oy + v0, oz + size, ox + u1, oy + v1, oz + size)
                    emitTri(col, ox + u0, oy + v0, oz + size, ox + u1, oy + v1, oz + size, ox + u0, oy + v1, oz + size)
                    emitTri(col, ox + u0, oy + v0, oz, ox + u1, oy + v1, oz, ox + u1, oy + v0, oz)
                    emitTri(col, ox + u0, oy + v0, oz, ox + u0, oy + v1, oz, ox + u1, oy + v1, oz)
                    // +Y and -Y faces
                    emitTri(col, ox + u0, oy + size, oz + v0, ox + u1, oy + size, oz + v1, ox + u1, oy + size, oz + v0)
                    emitTri(col, ox + u0, oy + size, oz + v0, ox + u0, oy + size, oz + v1, ox + u1, oy + size, oz + v1)
                    emitTri(col, ox + u0, oy, oz + v0, ox + u1, oy, oz + v0, ox + u1, oy, oz + v1)
                    emitTri(col, ox + u0, oy, oz + v0, ox + u1, oy, oz + v1, ox + u0, oy, oz + v1)
                    // +X and -X faces
                    emitTri(col, ox + size, oy + u0, oz + v0, ox + size, oy + u1, oz + v0, ox + size, oy + u1, oz + v1)
                    emitTri(col, ox + size, oy + u0, oz + v0, ox + size, oy + u1, oz + v1, ox + size, oy + u0, oz + v1)
                    emitTri(col, ox, oy + u0, oz + v0, ox, oy + u1, oz + v1, ox, oy + u1, oz + v0)
                    emitTri(col, ox, oy + u0, oz + v0, ox, oy + u0, oz + v1, ox, oy + u1, oz + v1)
                }
            }
        }
        return triCount to out.toByteArray()
    }

    @Test fun multiBodyDecodeExtractsExactBodiesAndCreaseEdges() {
        // 4 closed boxes, sub=4 -> 4 * 6 * 16 * 2 = 768 tris; each box has 12 sharp edges * 4 segments = 48 segments
        val (n, bytes) = buildMultiBodyWire(bodyCount = 4, sub = 4)
        assertEquals(768, n)
        val mesh = PlotMesh.decode(mapOf("key" to "2|/p|m", "n" to n.toLong(), "box3" to listOf(0L, 0L, 0L, 100L, 100L, 100L), "mesh" to bytes))
        assertEquals(4, mesh.bodies.size)
        for (body in mesh.bodies) {
            assertEquals(192, body.triCount)
            assertEquals(192 * 3, body.vertCount)
            // 12 edges of a cube subdivided 4x = 48 sharp crease segments = 96 edge vertices
            assertEquals(48 * 2, body.edgeCount)
        }
        assertEquals(n * 3 * 9, mesh.packed.size)
        assertEquals(4 * 48 * 6, mesh.edges.size)
    }

    @Test fun benchmarkDecodeAndPartDecode() {
        // 8 closed mechanical bodies, sub=29 -> 8 * 12 * 841 = 80,736 triangles (~80k tris)
        val (n, bytes) = buildMultiBodyWire(bodyCount = 8, sub = 29)
        val frame = mapOf("key" to "2|/p|bench", "n" to n.toLong(), "box3" to listOf(0L, 0L, 0L, 1000L, 1000L, 1000L), "mesh" to bytes)

        // Cold run
        val tCold0 = System.nanoTime()
        val mCold = PlotMesh.decode(frame)
        val coldMs = (System.nanoTime() - tCold0) / 1e6
        assertEquals(8, mCold.bodies.size)
        assertEquals(n * 3, mCold.colors.size)

        // Warm runs (5 iterations, report median)
        val times = DoubleArray(5)
        for (i in times.indices) {
            val t0 = System.nanoTime()
            val m = PlotMesh.decode(frame)
            times[i] = (System.nanoTime() - t0) / 1e6
            assertEquals(8, m.bodies.size)
        }
        times.sort()
        val warmMedMs = times[times.size / 2]

        // Part decode benchmark: 1 body (12 * 13^2 = 2,028 tris) x 40 instances = 81,120 tris
        val (pn, pbytes) = buildMultiBodyWire(bodyCount = 1, sub = 13)
        val instCount = 40
        val atBuf = ByteBuffer.allocate(instCount * 48).order(ByteOrder.LITTLE_ENDIAN)
        for (i in 0 until instCount) {
            atBuf.putFloat(1f).putFloat(0f).putFloat(0f).putFloat(i * 200f)
            atBuf.putFloat(0f).putFloat(1f).putFloat(0f).putFloat(0f)
            atBuf.putFloat(0f).putFloat(0f).putFloat(1f).putFloat(0f)
        }
        val atBytes = atBuf.array()
        val pTimes = DoubleArray(5)
        for (i in pTimes.indices) {
            val t0 = System.nanoTime()
            val g = PartGroup(PlotMesh.decodePart(pn, pbytes, atBytes))
            pTimes[i] = (System.nanoTime() - t0) / 1e6
            assertEquals(pn * instCount * 3, g.count)
        }
        pTimes.sort()
        val partMedMs = pTimes[pTimes.size / 2]

        println("BENCH_ANDROID_MESH: tris=$n cold=${"%.2f".format(coldMs)}ms warm_med=${"%.2f".format(warmMedMs)}ms bodies=${mCold.bodies.size} edge_segs=${mCold.edges.size / 6}")
        println("BENCH_ANDROID_PART: tris=${pn * instCount} (${pn}x$instCount) warm_med=${"%.2f".format(partMedMs)}ms")
        assertTrue(warmMedMs >= 0.0)
    }
}
