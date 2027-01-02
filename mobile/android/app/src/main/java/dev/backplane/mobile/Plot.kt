package dev.backplane.mobile

import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

// Plots from the hub as GPU-ready geometry. Nothing
// is decided here: which chunks, their order, colour and opacity come from
// the hub, which piece a tap picks from , the fade and zoom range from
// the screen. A plot lists each chunk as the index of one this app holds
// (of the plot it names, `base`) or the chunk itself; applying it is Plot.apply
// (law plot_delta_exact), so `held` always mirrors what the hub thinks
// this connection holds, index for index (a tap names a chunk by it).

// CBOR, as much as plots use:
// unsigned and negative ints, byte and text strings, arrays, maps. Keys 1
// and 31 are the hub's dictionary words "t" and "key".
object Cbor {
    fun decode(b: ByteArray): Any? {
        var i = 0
        fun u(k: Int) = b[k].toInt() and 255
        fun arg(ai: Int): Long? = when {
            ai < 24 -> ai.toLong()
            ai == 24 -> if (i < b.size) u(i++).toLong() else null
            ai == 25 -> if (i + 1 < b.size) { i += 2; ((u(i - 2) shl 8) or u(i - 1)).toLong() } else null
            ai == 26 -> if (i + 3 < b.size) { i += 4; (u(i - 4).toLong() shl 24) or (u(i - 3).toLong() shl 16) or (u(i - 2).toLong() shl 8) or u(i - 1).toLong() } else null
            else -> null
        }
        fun item(): Any? {
            if (i >= b.size) return null
            val h = u(i++)
            val n = arg(h and 31) ?: return null
            return when (h shr 5) {
                0 -> n
                1 -> -1 - n
                2 -> { val k = n.toInt(); if (i + k > b.size) null else b.copyOfRange(i, i + k).also { i += k } }
                3 -> { val k = n.toInt(); if (i + k > b.size) null else String(b, i, k, Charsets.UTF_8).also { i += k } }
                4 -> ArrayList<Any?>(n.toInt()).apply { repeat(n.toInt()) { add(item()) } }
                5 -> HashMap<String, Any?>().apply {
                    repeat(n.toInt()) {
                        val k = item()
                        val key = when (k) { 1L -> "t"; 31L -> "key"; is Long -> k.toString(); else -> k as? String ?: "" }
                        put(key, item())
                    }
                }
                else -> null
            }
        }
        return item()
    }
}

// Varints (7 bits a byte, low first) and zigzag, as Enc writes them.
class Varints(private val b: ByteArray) {
    private var i = 0
    var valid = true
        private set
    val more get() = valid && i < b.size

    fun next(): Int {
        if (i >= b.size) { valid = false; return 0 }
        val b0 = b[i++].toInt() and 255
        if (b0 < 128) return b0
        var acc = b0 and 127
        var sh = 7
        while (sh <= 28) {
            if (i >= b.size) { valid = false; return 0 }
            val v = b[i++].toInt() and 255
            if (sh == 28 && v and 0xF0 != 0) { valid = false; return 0 }
            acc = acc or ((v and 127) shl sh)
            if (v < 128) return acc
            sh += 7
        }
        valid = false
        return 0
    }

    fun signed(): Int { val z = next(); return (z ushr 1) xor -(z and 1) }
}

private fun Map<String, Any?>.int(k: String, d: Int = 0) = (this[k] as? Long)?.toInt() ?: d

// One chunk, decoded once: capsules (ax ay bx by r, micrometres; a dot is
// a capsule of no length) and fill triangles (x y, three per triangle);
// and its pieces, for tap hit tests: each piece's info index (what the hub
// is asked), its capsules and triangles, and its box.
// own: file-authored ink or a tint (fill with a width)
class PlotChunk(val layer: Int, val color: Int, val alpha: Float, val own: Boolean = false) {
    var name = "" // the hash of what is in it, when the hub gave one
    class Piece(val info: Int, val caps: IntRange, val tris: IntRange, val box: FloatArray)

    var caps = FloatArray(0)
    var tris = FloatArray(0)
    val pieces = ArrayList<Piece>()

    // how close a piece comes to (x, y), micrometres (0 inside a fill)
    fun distance(p: Piece, x: Float, y: Float): Float {
        var best = Float.MAX_VALUE
        for (k in p.caps) {
            val o = k * 5
            val ax = caps[o]; val ay = caps[o + 1]; val bx = caps[o + 2]; val by = caps[o + 3]
            val dx = bx - ax; val dy = by - ay
            val h = ((x - ax) * dx + (y - ay) * dy) / max(dx * dx + dy * dy, 1e-6f)
            val t = min(max(h, 0f), 1f)
            val ex = x - ax - dx * t; val ey = y - ay - dy * t
            best = min(best, sqrt(ex * ex + ey * ey) - caps[o + 4])
        }
        // inside a polygon: its signed triangles containing the point sum to non-zero
        var wind = 0
        val qx = x.toDouble()
        val qy = y.toDouble()
        for (k in p.tris) {
            val o = k * 6
            val ax = tris[o]; val ay = tris[o + 1]
            val bx = tris[o + 2]; val by = tris[o + 3]
            val cx = tris[o + 4]; val cy = tris[o + 5]
            // A tap on a shared chord must count just one side of it.
            // Reverse the edge and both the cross product and tie break flip.
            fun side(ux: Float, uy: Float, vx: Float, vy: Float): Double {
                val d = (ux.toDouble() - qx) * (vy.toDouble() - qy) - (uy.toDouble() - qy) * (vx.toDouble() - qx)
                if (d != 0.0) return d
                return if (uy == vy) vx.toDouble() - ux.toDouble() else uy.toDouble() - vy.toDouble()
            }
            val s0 = side(ax, ay, bx, by)
            val s1 = side(bx, by, cx, cy)
            val s2 = side(cx, cy, ax, ay)
            if (s0 > 0.0 && s1 > 0.0 && s2 > 0.0) wind += 1
            if (s0 < 0.0 && s1 < 0.0 && s2 < 0.0) wind -= 1
        }
        return if (wind != 0) 0f else best
    }

    companion object {
        fun decode(o: Map<String, Any?>): PlotChunk {
            val mode = o.int("m", 1)
            val c = PlotChunk(o.int("l"), o.int("c"), o.int("a", 255) / 255f, o.int("own") == 1 || (mode == 0 && o.int("w") != 0))
            val r = o.int("w") / 2f
            val v = Varints(o["d"] as? ByteArray ?: ByteArray(0))
            val caps = Floats()
            val tris = Floats()
            var px = 0
            var py = 0
            while (v.more) {
                val info = v.next()
                val c0 = caps.size / 5
                val t0 = tris.size / 6
                val pts = Floats()
                if (mode == 2) {
                    px += v.signed(); py += v.signed()
                    pts.add(px.toFloat(), py.toFloat())
                    caps.add(px.toFloat(), py.toFloat(), px.toFloat(), py.toFloat(), r)
                } else {
                    val n = v.next()
                    var k = 0
                    while (k < n && v.more) { px += v.signed(); py += v.signed(); pts.add(px.toFloat(), py.toFloat()); k++ }
                    val p = pts.array()
                    if (mode == 0) fill(p, p.size / 2, tris) else path(p, p.size / 2, r, caps)
                }
                val p = pts.array()
                var lx = Float.MAX_VALUE; var ly = Float.MAX_VALUE; var hx = -Float.MAX_VALUE; var hy = -Float.MAX_VALUE
                for (k in 0 until p.size / 2) { lx = min(lx, p[2 * k]); ly = min(ly, p[2 * k + 1]); hx = max(hx, p[2 * k]); hy = max(hy, p[2 * k + 1]) }
                val pad = if (mode == 0) 0f else r
                c.pieces.add(Piece(info, c0 until caps.size / 5, t0 until tris.size / 6, floatArrayOf(lx - pad, ly - pad, hx + pad, hy + pad)))
            }
            c.caps = caps.array()
            c.tris = tris.array()
            return c
        }

        private fun path(p: FloatArray, n: Int, r: Float, caps: Floats) {
            if (n == 1) { caps.add(p[0], p[1], p[0], p[1], r); return }
            for (k in 1 until n) caps.add(p[2 * k - 2], p[2 * k - 1], p[2 * k], p[2 * k + 1], r)
        }

        // Normalize each polygon's orientation so the stencil fills a layer as a union.
        // Accumulate shifted signed area in Double so small teardrops at large board
        // coordinates (e.g. 150,000 um) never lose sign precision in Float32.
        fun fill(p: FloatArray, n: Int, tris: Floats) {
            if (n < 3) return
            val x0 = p[0].toDouble()
            val y0 = p[1].toDouble()
            var area = 0.0
            for (k in 0 until n) {
                val j = (k + 1) % n
                area += (p[2 * k].toDouble() - x0) * (p[2 * j + 1].toDouble() - y0) -
                    (p[2 * j].toDouble() - x0) * (p[2 * k + 1].toDouble() - y0)
            }
            // Join neighbouring edges in pairs, then pair the resulting chords.
            // Each internal chord occurs twice in opposite directions, so the
            // signed triangles retain the contour's winding even around cutouts.
            // This keeps most triangles local instead of drawing every zone edge
            // all the way back to vertex zero. There are still n - 2 triangles.
            var step = 1
            while (step < n - 1) {
                var i = 0
                while (i < n - 1 - step) {
                    val mid = i + step
                    val end = min(i + 2 * step, n - 1)
                    val a = if (area >= 0.0) mid else end
                    val b = if (area >= 0.0) end else mid
                    tris.add(p[2 * i], p[2 * i + 1], p[2 * a], p[2 * a + 1], p[2 * b], p[2 * b + 1])
                    i += 2 * step
                }
                step *= 2
            }
        }
    }
}

// Smallest visible piece under the finger, with paint order breaking ties.
fun plotPick(
    chunks: List<PlotChunk>,
    qx: Float,
    qy: Float,
    tol: Float,
    face: IntArray?,
    shown: (Int) -> Boolean,
): Pair<Int, Int>? {
    var best: Pair<Int, Int>? = null
    var bestArea = Long.MAX_VALUE
    for ((ci, c) in chunks.withIndex()) {
        if (!shown(c.layer)) continue
        if (face != null && face.isNotEmpty() && c.layer !in face) continue
        for (p in c.pieces) {
            val b = p.box
            if (qx < b[0] - tol || qx > b[2] + tol || qy < b[1] - tol || qy > b[3] + tol) continue
            val area = min(max(b[2] - b[0], 1f) * max(b[3] - b[1], 1f) / 100f, 4e9f).toLong()
            if (area >= bestArea || c.distance(p, qx, qy) > tol) continue
            bestArea = area
            best = ci to p.info
        }
    }
    return best
}

/** A complete plot knows its size before the GL thread walks the layers in paint order. */
internal class PlotFloats(count: Int) {
    private val data = FloatArray(count)
    var size = 0
        private set

    fun addAll(xs: FloatArray) {
        xs.copyInto(data, size)
        size += xs.size
    }

    fun array(): FloatArray {
        check(size == data.size)
        return data
    }
}

class Floats {
    private var a = FloatArray(64)
    var size = 0
        private set

    fun add(x0: Float, y0: Float, x1: Float, y1: Float, x2: Float, y2: Float) {
        if (size + 6 > a.size) a = a.copyOf(maxOf(a.size * 2, size + 6))
        a[size++] = x0; a[size++] = y0
        a[size++] = x1; a[size++] = y1
        a[size++] = x2; a[size++] = y2
    }

    fun add(vararg xs: Float) {
        if (size + xs.size > a.size) a = a.copyOf(maxOf(a.size * 2, size + xs.size))
        for (x in xs) a[size++] = x
    }

    fun addAll(xs: FloatArray) {
        if (size + xs.size > a.size) a = a.copyOf(maxOf(a.size * 2, size + xs.size))
        System.arraycopy(xs, 0, a, size, xs.size)
        size += xs.size
    }

    fun array(): FloatArray = a.copyOf(size)
}

/** A distinct connected body within a 3D PlotMesh (grouped by quantized vertex connectivity,
 *  so spatially separate same-color bodies remain independently toggleable). */
data class MeshBody(
    val id: Int,
    val color: Int,
    val triCount: Int,
    val vertStart: Int,
    val vertCount: Int,
    val edgeStart: Int,
    val edgeCount: Int,
)

// A 3D model (Solid): triangles in board axes, micrometres, with a colour
// each; normals are the triangles' own.
class PlotMesh(
    val verts: FloatArray,
    val colors: IntArray,
    val box: FloatArray,
    val bodies: List<MeshBody> = emptyList(),
    val packed: FloatArray = FloatArray(0),
    val edges: FloatArray = FloatArray(0),
    /** A STEP's rough first picture (the frame's `level` 0): its model comes next. Nothing is marked, boxed or hidden on it, nor is it kept. */
    val rough: Boolean = false,
) {
    companion object {
        /** The most triangles this phone asks for in a STEP's rough first picture. */
        const val ROUGH_MOST = 120_000
        const val NO_ROOM = "This phone has too little free memory for the full detail"
        /** What decoding a triangle takes at its most: its corners twice (read, then sorted by body), its keys and the graphics buffer. */
        private const val BYTES_A_TRIANGLE = 400L
        private fun freeMemory(): Long { val r = Runtime.getRuntime(); return r.maxMemory() - r.totalMemory() + r.freeMemory() }
        private const val MAX_BODIES = 32
        private const val MAX_EDGE_SEGMENTS = 200_000
        private const val CREASE_COS = 0.866f // ~30 deg crease threshold for sharp CAD feature edges

        // Packed 63-bit key shifted by +1 so 0L is always the empty hash-table sentinel (zero fill loop).
        private fun packQuantized(ix: Int, iy: Int, iz: Int): Long {
            val ux = (ix.toLong() + (1L shl 20)) and 0x1FFFFFL
            val uy = (iy.toLong() + (1L shl 20)) and 0x1FFFFFL
            val uz = (iz.toLong() + (1L shl 20)) and 0x1FFFFFL
            return ((ux shl 42) or (uy shl 21) or uz) + 1L
        }

        private fun quantizeVertex(x: Float, y: Float, z: Float): Long {
            val ix = (kotlin.math.round(x * 0.1f).toLong() + (1L shl 20)) and 0x1FFFFFL
            val iy = (kotlin.math.round(y * 0.1f).toLong() + (1L shl 20)) and 0x1FFFFFL
            val iz = (kotlin.math.round(z * 0.1f).toLong() + (1L shl 20)) and 0x1FFFFFL
            return ((ix shl 42) or (iy shl 21) or iz) + 1L
        }

        private fun hash64(x: Long): Int {
            val h = x * -0x61c8864680b583ebL
            return (h xor (h ushr 32)).toInt()
        }

        private fun nextPow2(n: Int): Int {
            var p = 16
            while (p < n) p = p shl 1
            return p
        }

        private class EdgeTable(initialCap: Int, initialUsedCap: Int) {
            var cap = initialCap
            var mask = initialCap - 1
            var edgeA = LongArray(initialCap) // 0L = empty
            var edgeB = LongArray(initialCap)
            var edgeRef = IntArray(initialCap)
            var edgeFlags = ByteArray(initialCap)
            var usedSlots = IntArray(initialUsedCap)
            var usedCount = 0

            fun reset() {
                val ea = edgeA
                val us = usedSlots
                for (u in 0 until usedCount) ea[us[u]] = 0L
                usedCount = 0
            }

            fun insert(ka: Long, kb: Long, t: Int, e: Int, nx: Float, ny: Float, nz: Float, verts: FloatArray) {
                if (ka == kb) return
                val lo = if (ka < kb) ka else kb
                val hi = if (ka < kb) kb else ka
                if ((usedCount + 1) * 4 >= cap * 3) grow()
                val ea = edgeA
                val eb = edgeB
                val er = edgeRef
                val ef = edgeFlags
                val m = mask
                var slot = hash64(lo xor (hi * -0x61c8864680b583ebL)) and m
                while (true) {
                    val cur = ea[slot]
                    if (cur == 0L) {
                        ea[slot] = lo; eb[slot] = hi
                        er[slot] = (t shl 2) or e
                        ef[slot] = 1
                        if (usedCount == usedSlots.size) usedSlots = usedSlots.copyOf(usedSlots.size * 2)
                        usedSlots[usedCount++] = slot
                        return
                    }
                    if (cur == lo && eb[slot] == hi) {
                        if (ef[slot].toInt() != 3) {
                            val firstTri = er[slot] ushr 2
                            val fb = firstTri * 18
                            val dot = verts[fb + 3] * nx + verts[fb + 4] * ny + verts[fb + 5] * nz
                            ef[slot] = if (dot < CREASE_COS) 3 else 2
                        }
                        return
                    }
                    slot = (slot + 1) and m
                }
            }

            private fun grow() {
                val newCap = cap shl 1
                val newMask = newCap - 1
                val nA = LongArray(newCap)
                val nB = LongArray(newCap)
                val nR = IntArray(newCap)
                val nF = ByteArray(newCap)
                val oaArr = edgeA; val obArr = edgeB; val orArr = edgeRef; val ofArr = edgeFlags
                val us = usedSlots
                for (u in 0 until usedCount) {
                    val oldS = us[u]
                    val oa = oaArr[oldS]; val ob = obArr[oldS]
                    var s = hash64(oa xor (ob * -0x61c8864680b583ebL)) and newMask
                    while (nA[s] != 0L) s = (s + 1) and newMask
                    nA[s] = oa; nB[s] = ob; nR[s] = orArr[oldS]; nF[s] = ofArr[oldS]
                    us[u] = s
                }
                edgeA = nA; edgeB = nB; edgeRef = nR; edgeFlags = nF
                cap = newCap; mask = newMask
            }
        }

        /** Split triangles into spatially connected bodies (Union-Find on quantized vertices)
         *  and extract sharp feature edges per body. Runs on the decode worker thread. */
        fun analyzeBodiesAndEdges(
            verts: FloatArray,
            colors: IntArray,
            cancelled: () -> Boolean = { false },
        ): Triple<List<MeshBody>, FloatArray, FloatArray> =
            analyzeBodiesAndEdgesInternal(verts, colors, null, cancelled)

        private fun analyzeBodiesAndEdgesInternal(
            verts: FloatArray,
            colors: IntArray,
            precomputedKeys: LongArray?,
            cancelled: () -> Boolean,
        ): Triple<List<MeshBody>, FloatArray, FloatArray> {
            val triCount = colors.size / 3
            if (triCount <= 0) return Triple(emptyList(), FloatArray(0), FloatArray(0))

            // 1. Connected-component Union-Find over quantized vertices using zero-fill primitive table
            val parent = IntArray(triCount) { it }
            val rank = ByteArray(triCount)

            val qKeys = precomputedKeys ?: LongArray(triCount * 3).also { out ->
                for (i in 0 until triCount * 3) {
                    val o = i * 6
                    out[i] = quantizeVertex(verts[o], verts[o + 1], verts[o + 2])
                }
            }

            var vCap = nextPow2(minOf(maxOf(triCount, 32), 262_144))
            var vMask = vCap - 1
            var vKeys = LongArray(vCap) // 0L = empty
            var vVals = IntArray(vCap)
            var vCount = 0

            for (t in 0 until triCount) {
                if ((t and 511) == 0 && cancelled()) throw java.util.concurrent.CancellationException()
                val ci = t * 3
                for (c in 0 until 3) {
                    val q = qKeys[ci + c]
                    if ((vCount + 1) * 4 >= vCap * 3) {
                        val newCap = vCap shl 1
                        val newMask = newCap - 1
                        val nk = LongArray(newCap)
                        val nv = IntArray(newCap)
                        for (i in 0 until vCap) {
                            val ok = vKeys[i]
                            if (ok != 0L) {
                                var s = hash64(ok) and newMask
                                while (nk[s] != 0L) s = (s + 1) and newMask
                                nk[s] = ok; nv[s] = vVals[i]
                            }
                        }
                        vKeys = nk; vVals = nv; vCap = newCap; vMask = newMask
                    }
                    var slot = hash64(q) and vMask
                    while (true) {
                        val cur = vKeys[slot]
                        if (cur == 0L) {
                            vKeys[slot] = q; vVals[slot] = t; vCount++
                            break
                        }
                        if (cur == q) {
                            var ra = t
                            while (parent[ra] != ra) { parent[ra] = parent[parent[ra]]; ra = parent[ra] }
                            var rb = vVals[slot]
                            while (parent[rb] != rb) { parent[rb] = parent[parent[rb]]; rb = parent[rb] }
                            if (ra != rb) {
                                if (rank[ra] < rank[rb]) { val tmp = ra; ra = rb; rb = tmp }
                                parent[rb] = ra
                                if (rank[ra] == rank[rb]) rank[ra] = (rank[ra] + 1).toByte()
                            }
                            break
                        }
                        slot = (slot + 1) and vMask
                    }
                }
            }

            // 2. Group triangles by component root via dense IDs + CSR counting sort (zero boxed Ints)
            val rootToComp = IntArray(triCount) { -1 }
            val triComp = IntArray(triCount)
            var compCounts = IntArray(16)
            var compFirst = IntArray(16)
            var numComps = 0
            for (t in 0 until triCount) {
                var r = t
                while (parent[r] != r) { parent[r] = parent[parent[r]]; r = parent[r] }
                var cid = rootToComp[r]
                if (cid < 0) {
                    cid = numComps++
                    rootToComp[r] = cid
                    if (cid >= compCounts.size) {
                        compCounts = compCounts.copyOf(compCounts.size * 2)
                        compFirst = compFirst.copyOf(compFirst.size * 2)
                    }
                    compFirst[cid] = t
                }
                triComp[t] = cid
                compCounts[cid]++
            }

            val offsets = IntArray(numComps + 1)
            for (c in 0 until numComps) offsets[c + 1] = offsets[c] + compCounts[c]
            val cursors = offsets.copyOf()
            val orderedTris = IntArray(triCount)
            for (t in 0 until triCount) {
                val c = triComp[t]
                orderedTris[cursors[c]++] = t
            }

            val compOrder = Array(numComps) { it }
            compOrder.sortWith { a, b ->
                val cmp = compCounts[b].compareTo(compCounts[a])
                if (cmp != 0) cmp else compFirst[a].compareTo(compFirst[b])
            }
            val bodyCount = minOf(numComps, MAX_BODIES)

            // 3. Pack vertices contiguously by body and extract sharp CAD feature edges using primitive EdgeTable
            val packed = FloatArray(colors.size * 9)
            val edgeFloats = Floats()
            val bodies = ArrayList<MeshBody>(bodyCount)
            var vertCursor = 0
            var totalEdgeSegs = 0

            val maxBodyTris = if (numComps > 0) compCounts[compOrder[0]] else 0
            val edgeTable = EdgeTable(
                initialCap = nextPow2(minOf(maxOf(maxBodyTris * 2, 32), 262_144)),
                initialUsedCap = minOf(maxOf(maxBodyTris * 2, 32), 131_072),
            )

            for (bodyIdx in 0 until bodyCount) {
                if (cancelled()) throw java.util.concurrent.CancellationException()
                val vStart = vertCursor
                val eStart = edgeFloats.size / 3
                val collectEdges = totalEdgeSegs < MAX_EDGE_SEGMENTS
                if (collectEdges && edgeTable.usedCount > 0) edgeTable.reset()

                var firstColor = -1
                var singleColor = true
                var colorCounts: HashMap<Int, Int>? = null
                var bodyTriCount = 0

                val compEnd = if (bodyIdx < MAX_BODIES - 1 || numComps <= MAX_BODIES) bodyIdx + 1 else numComps
                for (ci in bodyIdx until compEnd) {
                    val c = compOrder[ci]
                    val start = offsets[c]; val end = offsets[c + 1]
                    bodyTriCount += (end - start)
                    for (p in start until end) {
                        val t = orderedTris[p]
                        val col = colors[t * 3] and 0xFFFFFF
                        if (firstColor < 0) {
                            firstColor = col
                        } else if (singleColor && col != firstColor) {
                            singleColor = false
                            colorCounts = HashMap<Int, Int>().also { it[firstColor] = (vertCursor - vStart) / 3 }
                        }
                        if (!singleColor) {
                            val cc = colorCounts!!
                            cc[col] = (cc[col] ?: 0) + 1
                        }
                        val r = ((col shr 16) and 255) / 255f
                        val g = ((col shr 8) and 255) / 255f
                        val b = (col and 255) / 255f
                        val vBase = t * 18
                        var dst = vertCursor * 9
                        packed[dst] = verts[vBase]; packed[dst + 1] = verts[vBase + 1]; packed[dst + 2] = verts[vBase + 2]
                        packed[dst + 3] = verts[vBase + 3]; packed[dst + 4] = verts[vBase + 4]; packed[dst + 5] = verts[vBase + 5]
                        packed[dst + 6] = r; packed[dst + 7] = g; packed[dst + 8] = b
                        dst += 9
                        packed[dst] = verts[vBase + 6]; packed[dst + 1] = verts[vBase + 7]; packed[dst + 2] = verts[vBase + 8]
                        packed[dst + 3] = verts[vBase + 9]; packed[dst + 4] = verts[vBase + 10]; packed[dst + 5] = verts[vBase + 11]
                        packed[dst + 6] = r; packed[dst + 7] = g; packed[dst + 8] = b
                        dst += 9
                        packed[dst] = verts[vBase + 12]; packed[dst + 1] = verts[vBase + 13]; packed[dst + 2] = verts[vBase + 14]
                        packed[dst + 3] = verts[vBase + 15]; packed[dst + 4] = verts[vBase + 16]; packed[dst + 5] = verts[vBase + 17]
                        packed[dst + 6] = r; packed[dst + 7] = g; packed[dst + 8] = b
                        vertCursor += 3

                        if (collectEdges) {
                            val nx = verts[vBase + 3]; val ny = verts[vBase + 4]; val nz = verts[vBase + 5]
                            val q0 = qKeys[t * 3]; val q1 = qKeys[t * 3 + 1]; val q2 = qKeys[t * 3 + 2]
                            edgeTable.insert(q0, q1, t, 0, nx, ny, nz, verts)
                            edgeTable.insert(q1, q2, t, 1, nx, ny, nz, verts)
                            edgeTable.insert(q2, q0, t, 2, nx, ny, nz, verts)
                        }
                    }
                }

                if (collectEdges) {
                    val us = edgeTable.usedSlots
                    val ef = edgeTable.edgeFlags
                    val er = edgeTable.edgeRef
                    for (u in 0 until edgeTable.usedCount) {
                        if (totalEdgeSegs >= MAX_EDGE_SEGMENTS) break
                        val s = us[u]
                        val fl = ef[s].toInt()
                        if (fl == 1 || fl == 3) {
                            val ref = er[s]
                            val t = ref ushr 2
                            val e = ref and 3
                            val vBase = t * 18
                            val p0 = vBase + e * 6
                            val p1 = vBase + ((e + 1) % 3) * 6
                            edgeFloats.add(verts[p0], verts[p0 + 1], verts[p0 + 2], verts[p1], verts[p1 + 1], verts[p1 + 2])
                            totalEdgeSegs++
                        }
                    }
                }

                val domColor = if (singleColor) (if (firstColor >= 0) firstColor else 0xCCCCCC)
                    else (colorCounts?.maxByOrNull { it.value }?.key ?: 0xCCCCCC)
                val vCount = vertCursor - vStart
                val eCount = edgeFloats.size / 3 - eStart
                bodies.add(MeshBody(bodyIdx, domColor, bodyTriCount, vStart, vCount, eStart, eCount))
            }

            return Triple(bodies, packed, edgeFloats.array())
        }

        fun decode(o: Map<String, Any?>, cancelled: () -> Boolean = { false }): PlotMesh {
            val n = o.int("n")
            val bytes = o["mesh"] as? ByteArray ?: ByteArray(0)
            require(n > 0 && n <= (64 shl 20) / 84 && bytes.size >= n * 10) { "Invalid or oversized model" }
            val rough = PlotStore.isRough(o)
            if (!rough && n * BYTES_A_TRIANGLE > freeMemory()) throw OutOfMemoryError(NO_ROOM)
            val b = (o["box3"] as? List<*>)?.map { ((it as? Long) ?: 0L).toInt() * 10f } ?: emptyList()
            val v = Varints(bytes)
            val verts = FloatArray(n * 18)
            val colors = IntArray(n * 3)
            val qKeys = LongArray(n * 3)
            var color = 0
            var px = 0; var py = 0; var pz = 0
            for (t in 0 until n) {
                if ((t and 255) == 0 && cancelled()) throw java.util.concurrent.CancellationException()
                color = color xor v.next()
                px += v.signed(); py += v.signed(); pz += v.signed()
                val ax = px * 10f; val ay = py * 10f; val az = pz * 10f
                val qa = packQuantized(px, py, pz)
                px += v.signed(); py += v.signed(); pz += v.signed()
                val bx = px * 10f; val by = py * 10f; val bz = pz * 10f
                val qb = packQuantized(px, py, pz)
                px += v.signed(); py += v.signed(); pz += v.signed()
                val cx = px * 10f; val cy = py * 10f; val cz = pz * 10f
                val qc = packQuantized(px, py, pz)
                require(v.valid) { "Incomplete model" }
                val ux = bx - ax; val uy = by - ay; val uz = bz - az
                val vx = cx - ax; val vy = cy - ay; val vz = cz - az
                var nx = uy * vz - uz * vy; var ny = uz * vx - ux * vz; var nz = ux * vy - uy * vx
                val lsq = nx * nx + ny * ny + nz * nz
                if (lsq > 0f) { val inv = 1f / sqrt(lsq); nx *= inv; ny *= inv; nz *= inv } else { nx = 0f; ny = 0f; nz = 1f }
                val base = t * 18
                verts[base] = ax; verts[base + 1] = ay; verts[base + 2] = az
                verts[base + 3] = nx; verts[base + 4] = ny; verts[base + 5] = nz
                verts[base + 6] = bx; verts[base + 7] = by; verts[base + 8] = bz
                verts[base + 9] = nx; verts[base + 10] = ny; verts[base + 11] = nz
                verts[base + 12] = cx; verts[base + 13] = cy; verts[base + 14] = cz
                verts[base + 15] = nx; verts[base + 16] = ny; verts[base + 17] = nz
                val ci = t * 3
                colors[ci] = color; colors[ci + 1] = color; colors[ci + 2] = color
                qKeys[ci] = qa; qKeys[ci + 1] = qb; qKeys[ci + 2] = qc
            }
            require(!v.more && v.valid) { "Unexpected model bytes" }
            val (bodies, packed, edges) = analyzeBodiesAndEdgesInternal(verts, colors, qKeys, cancelled)
            // (a rough picture's pieces are not the model's: none are listed until it is there)
            return PlotMesh(verts, colors, if (b.size == 6) b.toFloatArray() else FloatArray(0), if (rough) emptyList() else bodies, packed, edges, rough)
        }
        /** A part frame's model placed at each instance: `at` is 12 little-endian f32 an instance, a row-major 3x4 affine from the
         *  mesh's integer coordinates to the board model's, applied to the integers before the 10 µm scale (as the board's mesh goes). */
        fun decodePart(n: Int, bytes: ByteArray, at: ByteArray, cancelled: () -> Boolean = { false }): PlotMesh {
            require(n > 0 && n <= (64 shl 20) / 84 && bytes.size >= n * 10) { "Invalid or oversized part" }
            require(at.isNotEmpty() && at.size % 48 == 0) { "Invalid part placement" }
            val k = at.size / 48
            require(n.toLong() * k <= (64 shl 20) / 84) { "Too many part triangles" }
            val v = Varints(bytes)
            val raw = FloatArray(n * 9)
            val colors = IntArray(n)
            var color = 0
            var px = 0; var py = 0; var pz = 0
            for (t in 0 until n) {
                color = color xor v.next()
                val rb = t * 9
                px += v.signed(); py += v.signed(); pz += v.signed()
                raw[rb] = px.toFloat(); raw[rb + 1] = py.toFloat(); raw[rb + 2] = pz.toFloat()
                px += v.signed(); py += v.signed(); pz += v.signed()
                raw[rb + 3] = px.toFloat(); raw[rb + 4] = py.toFloat(); raw[rb + 5] = pz.toFloat()
                px += v.signed(); py += v.signed(); pz += v.signed()
                raw[rb + 6] = px.toFloat(); raw[rb + 7] = py.toFloat(); raw[rb + 8] = pz.toFloat()
                require(v.valid) { "Incomplete part" }
                colors[t] = color
            }
            require(!v.more && v.valid) { "Unexpected part bytes" }
            val verts = FloatArray(n * k * 18)
            val cols = IntArray(n * k * 3)
            val bb = java.nio.ByteBuffer.wrap(at).order(java.nio.ByteOrder.LITTLE_ENDIAN)
            var vOut = 0
            var cOut = 0
            for (inst in 0 until k) {
                if (cancelled()) throw java.util.concurrent.CancellationException()
                val off = inst * 48
                val a0 = bb.getFloat(off); val a1 = bb.getFloat(off + 4); val a2 = bb.getFloat(off + 8); val a3 = bb.getFloat(off + 12)
                val a4 = bb.getFloat(off + 16); val a5 = bb.getFloat(off + 20); val a6 = bb.getFloat(off + 24); val a7 = bb.getFloat(off + 28)
                val a8 = bb.getFloat(off + 32); val a9 = bb.getFloat(off + 36); val a10 = bb.getFloat(off + 40); val a11 = bb.getFloat(off + 44)
                require(a0.isFinite() && a1.isFinite() && a2.isFinite() && a3.isFinite() &&
                    a4.isFinite() && a5.isFinite() && a6.isFinite() && a7.isFinite() &&
                    a8.isFinite() && a9.isFinite() && a10.isFinite() && a11.isFinite()) { "Invalid part placement" }
                for (t in 0 until n) {
                    val rb = t * 9
                    val x0 = raw[rb]; val y0 = raw[rb + 1]; val z0 = raw[rb + 2]
                    val x1 = raw[rb + 3]; val y1 = raw[rb + 4]; val z1 = raw[rb + 5]
                    val x2 = raw[rb + 6]; val y2 = raw[rb + 7]; val z2 = raw[rb + 8]
                    val q0x = (a0 * x0 + a1 * y0 + a2 * z0 + a3) * 10f
                    val q0y = (a4 * x0 + a5 * y0 + a6 * z0 + a7) * 10f
                    val q0z = (a8 * x0 + a9 * y0 + a10 * z0 + a11) * 10f
                    val q1x = (a0 * x1 + a1 * y1 + a2 * z1 + a3) * 10f
                    val q1y = (a4 * x1 + a5 * y1 + a6 * z1 + a7) * 10f
                    val q1z = (a8 * x1 + a9 * y1 + a10 * z1 + a11) * 10f
                    val q2x = (a0 * x2 + a1 * y2 + a2 * z2 + a3) * 10f
                    val q2y = (a4 * x2 + a5 * y2 + a6 * z2 + a7) * 10f
                    val q2z = (a8 * x2 + a9 * y2 + a10 * z2 + a11) * 10f
                    val ux = q1x - q0x; val uy = q1y - q0y; val uz = q1z - q0z
                    val vx = q2x - q0x; val vy = q2y - q0y; val vz = q2z - q0z
                    var nx = uy * vz - uz * vy; var ny = uz * vx - ux * vz; var nz = ux * vy - uy * vx
                    val lsq = nx * nx + ny * ny + nz * nz
                    if (lsq > 0f) { val inv = 1f / sqrt(lsq); nx *= inv; ny *= inv; nz *= inv } else { nx = 0f; ny = 0f; nz = 1f }
                    verts[vOut] = q0x; verts[vOut + 1] = q0y; verts[vOut + 2] = q0z
                    verts[vOut + 3] = nx; verts[vOut + 4] = ny; verts[vOut + 5] = nz
                    verts[vOut + 6] = q1x; verts[vOut + 7] = q1y; verts[vOut + 8] = q1z
                    verts[vOut + 9] = nx; verts[vOut + 10] = ny; verts[vOut + 11] = nz
                    verts[vOut + 12] = q2x; verts[vOut + 13] = q2y; verts[vOut + 14] = q2z
                    verts[vOut + 15] = nx; verts[vOut + 16] = ny; verts[vOut + 17] = nz
                    vOut += 18
                    val col = colors[t]
                    cols[cOut] = col; cols[cOut + 1] = col; cols[cOut + 2] = col
                    cOut += 3
                }
            }
            return PlotMesh(verts, cols, FloatArray(0))
        }

        /** A part group's opacity `ms` after it showed (the desktop's fade_at). */
        const val FADE_MS = 300f
        fun fadeAt(ms: Float) = (ms / FADE_MS).coerceIn(0f, 1f)
        /** "parts n/N" while parts stream, "" when there are none to wait for. */
        fun progress(done: Int, of: Int) = if (of <= 0 || done >= of) "" else "parts $done/$of"

        /** A model's id: FNV-1a, 64 bits, of its wire bytes, as 16 hex digits (the hub's plot::mesh_id); `viewer.watch {kept}` names the cached model with it. */
        fun id(d: ByteArray): String {
            var h = -0x340d631b7bdddcdbL // 0xcbf29ce484222325
            for (b in d) { h = (h xor (b.toLong() and 255)) * 0x100000001b3L }
            return java.lang.Long.toUnsignedString(h, 16).padStart(16, '0')
        }
    }
}

/** The last model each view showed (hub, thread, kind, path), as the hub sent it, in the app's cache folder: shown at once when the view opens
 *  again, on another launch or offline, and not downloaded again while the hub's model is the same. The newest few are kept. */
object MeshDisk {
    private const val MOST = 8
    var dir: java.io.File? = null
    private fun file(slot: String) = dir?.let { java.io.File(it, PlotMesh.id(slot.toByteArray()) + ".bin") }
    /** {key, n, box3, mesh}: the frame's own fields, so PlotMesh.decode reads it as it reads the wire */
    fun load(slot: String): Map<String, Any?>? = runCatching {
        val f = file(slot)?.takeIf { slot.isNotEmpty() && it.isFile } ?: return null
        java.io.DataInputStream(f.inputStream().buffered()).use { i ->
            val key = i.readUTF(); val n = i.readInt(); val box = List(i.readInt()) { i.readLong() }; val mesh = ByteArray(i.readInt()).also { i.readFully(it) }
            f.setLastModified(System.currentTimeMillis())
            mapOf("key" to key, "n" to n.toLong(), "box3" to box, "mesh" to mesh)
        }
    }.getOrNull()
    fun save(slot: String, key: String, n: Int, box3: List<Long>, mesh: ByteArray) {
        val f = file(slot)?.takeIf { slot.isNotEmpty() } ?: return
        runCatching {
            f.parentFile?.mkdirs()
            val tmp = java.io.File(f.path + ".tmp")
            java.io.DataOutputStream(tmp.outputStream().buffered()).use { o -> o.writeUTF(key); o.writeInt(n); o.writeInt(box3.size); box3.forEach { o.writeLong(it) }; o.writeInt(mesh.size); o.write(mesh) }
            tmp.renameTo(f)
            f.parentFile?.listFiles { x -> x.name.endsWith(".bin") }?.sortedByDescending { it.lastModified() }?.drop(MOST)?.forEach { it.delete() }
        }
    }
}

// What the renderer draws: the chunks in paint order and which of them
// just arrived (they fade in), the box, the board's rectangle (empty
// from an older hub, or x0 > x1 for a schematic) and thickness, or why
// there is nothing to draw. fam: the file the source is a version of
// (versions of one file share it; the key itself when the hub names none).
class PlotFrame(
    val key: String, val box: FloatArray, val edge: FloatArray, val thick: Float, val chunks: List<PlotChunk>, val fresh: Set<Int>,
    val none: String, val at: Long, val fam: String = key, val badReference: Boolean = false,
)

class MeshFrame(val key: String, val mesh: PlotMesh?, val none: String, val at: Long, val decoding: Boolean = false) {
    /** What is on show is the rough first picture: the quiet line under it says that detail is loading, or why none comes. */
    val rough get() = mesh?.rough == true
    val detail get() = if (!rough) "" else none.ifEmpty { Msg.gpui_c_solid_sharpening }
}

// Exact bytes identify a revision; no hash collision can reuse old geometry.
// The demultiplexer stays free to cancel work while one mesh is being built.
private class PlotMeshAssets {
    private data class Entry(val n: Int, val bytes: ByteArray, val frame: MeshFrame)
    private val entries = LinkedHashMap<String, Entry>(8, 0.75f, true)
    private val tickets = HashMap<String, Long>()
    private var serial = 0L
    private var generation = 0
    @Synchronized fun epoch() = generation
    @Synchronized fun reset() { generation++; serial++; entries.clear(); tickets.clear() }
    @Synchronized fun issue(key: String, epoch: Int): Long? {
        if (generation != epoch) return null
        serial++; tickets.clear(); tickets[key] = serial; return serial
    }
    @Synchronized fun current(key: String, ticket: Long) = tickets[key] == ticket
    @Synchronized fun frame(key: String) = entries[key]?.frame
    @Synchronized fun same(key: String, n: Int, bytes: ByteArray): PlotMesh? =
        entries[key]?.takeIf { it.n == n && it.bytes.contentEquals(bytes) }?.frame?.mesh
    @Synchronized fun put(key: String, n: Int, bytes: ByteArray, mesh: PlotMesh, ticket: Long) {
        if (!current(key, ticket)) return
        entries[key] = Entry(n, bytes, MeshFrame(key, mesh, "", System.currentTimeMillis()))
        fun size() = entries.values.sumOf { e ->
            val m = e.frame.mesh
            e.bytes.size.toLong() +
                (m?.verts?.size ?: 0) * 4L +
                (m?.colors?.size ?: 0) * 4L +
                (m?.packed?.size ?: 0) * 4L +
                (m?.edges?.size ?: 0) * 4L
        }
        while (entries.size > 4 || (size() > (64L shl 20) && entries.size > 1)) entries.remove(entries.keys.first())
    }
}

/** Which plots reach the view on show, pure so it is tested (PlotStoreGateTest): after `begin` (a viewer switches) what comes waits
 *  until `shown` names the view's keys, then what waited for them is released and the rest dropped; a plot for a key the view does not
 *  show (late, for the view that was left) is dropped. `same`: a newer parked item replaces an older one of the key. */
class ViewGate<T>(private val same: (T, T) -> Boolean = { _, _ -> true }) {
    var accept: Set<String>? = emptySet(); private set
    private val parked = ArrayList<Pair<String, T>>()
    /** The latest watch: only its answer (`shown` of this serial) opens the gate; an older one's, for a viewer that was left, is dropped */
    var serial = 0; private set
    fun begin(): Int { accept = null; parked.clear(); return ++serial }
    fun stop() { serial++; accept = emptySet(); parked.clear() }
    /** true: show it; false: drop it; null: park it (the view's keys are not known yet) */
    fun wanted(key: String): Boolean? = accept?.contains(key)
    fun park(key: String, item: T) { parked.removeAll { it.first == key && same(it.second, item) }; parked.add(key to item) }
    fun shown(keys: Collection<String>, of: Int = serial): List<T> { if (of != serial) return emptyList(); val a = keys.toSet(); accept = a; val out = parked.filter { it.first in a }.map { it.second }; parked.clear(); return out }
}

/** The pieces the hub counts on this connection holding, per picture: a change lists a piece by its place in the picture the frame names
 *  (`base`; none named is the last one applied). Split shows two pictures at once, so the last one received is not always that one. */
internal class HeldPieces<T>(private val most: Int = 4) {
    private val pictures = LinkedHashMap<String, Pair<String, List<T>>>()
    private var last = ""
    fun of(base: String, id: String? = null): List<T> =
        pictures[base.ifEmpty { last }]?.takeIf { id == null || it.first == id }?.second.orEmpty()
    fun keep(key: String, all: List<T>, id: String = "") {
        pictures.remove(key); pictures[key] = id to all; last = key
        while (pictures.size > most) pictures.remove(pictures.keys.first())
    }
    fun clear() { pictures.clear(); last = "" }
}

/** 2D pieces by the hash of what is in them (`keptChunks`): a watch names them, and the hub sends a piece it was named as its hash alone.
 *  Names go up the line, 19 bytes each: a watch names only what the last picture of its own page had. */
internal class KeptPieces<T : Any>(private val most: Int = 1024) {
    private val all = LinkedHashMap<String, T>(64, 0.75f, true)
    private val pictures = LinkedHashMap<String, List<String>>(16, 0.75f, true) // by the hub's key of the plot
    private val opened = LinkedHashMap<String, String>(16, 0.75f, true)         // the plot a page showed last
    fun picture(key: String, names: List<String>) { pictures[key] = names; while (pictures.size > 16) pictures.remove(pictures.keys.first()) }
    /** The hub answered a page's watch with the keys of its plots. */
    fun opened(pages: List<String>, keys: List<String>) {
        for (p in pages) keys.firstOrNull { it.startsWith(p.substringBefore('|') + "|") }?.let { opened[p] = it }
        while (opened.size > 64) opened.remove(opened.keys.first())
    }
    fun names(pages: List<String>): List<String> = pages.flatMap { p -> opened[p]?.let { pictures[it] }.orEmpty() }.distinct().filter { all.containsKey(it) }
    // Pin this watch's offer across late frames from another sheet or tab.
    private var offered: Map<String, T> = emptyMap()
    fun offer(pages: List<String>): List<String> = names(pages).also { hashes ->
        offered = hashes.associateWith { all.getValue(it) }
    }
    /** One picture: its new pieces are kept, and the ones it only names are answered. Those are looked up first: a big board's new pieces
     *  may push out the very ones it names. */
    fun take(fresh: List<Pair<String, T>>, named: List<String>): Map<String, T> {
        val found = HashMap<String, T>()
        for (h in named) (all[h] ?: offered[h])?.let { found[h] = it }
        for ((h, piece) in fresh) { all[h] = piece; while (all.size > most) all.remove(all.keys.first()) }
        return found
    }
}

class PlotStore {
    var frame by mutableStateOf<PlotFrame?>(null)
        private set
    var mesh by mutableStateOf<MeshFrame?>(null)
        private set
    private val held = HeldPieces<PlotChunk>()
    // Content-addressed 2D chunk cache (keptChunks) surviving board/tab switches.
    private val kept2D = KeptPieces<PlotChunk>()
    fun keptChunkHashes(pages: List<String>): List<String> = kept2D.offer(pages)
    fun opened(pages: List<String>, keys: List<String>) = kept2D.opened(pages, keys)
    var watchWhole: ((String) -> Unit)? = null
    private val recovering = mutableSetOf<String>()
    fun current(serial: Int) = gate.serial == serial
    fun needsRecovery(key: String, serial: Int) = current(serial) && key in recovering && wanted(key) == true
    fun stop() { gate.stop(); disk = null; stopRecovery(); queue.execute { model.clear() } }
    fun retry(key: String) { if (wanted(key) == true) watchWhole?.invoke(key) }
    private fun show(f: PlotFrame) {
        frame = f; keepFrame()
        if (!f.badReference) recovering.remove(f.key)
        else if (recovering.add(f.key)) retry(f.key)
    }
    /** The 3D model's frame received last (on `queue`): a changed one comes as a patch of it. */
    private val model = HeldModel()
    /** A patch that did not fit it: the whole model is asked for, once; the one on show stays until it comes. */
    private fun lost(key: String) { if (wanted(key) != false && recovering.add(key)) retry(key) }
    private fun stopRecovery() {
        watchWhole = null; recovering.clear(); kept2D.offer(emptyList())
    }
    val parts = PartsStore()
    /** A 3D model's frames other than the model (`parts`, `part`: kicad's native board mesher streams the parts after the board), already
     *  gated to the view on show (route), to the parts store. A `parts` frame may come alone when the phone's kept model was the board. */
    var more: ((String, Map<String, Any?>) -> Unit)? = { k, o -> parts.receive(k, o) }
    private val splitFrames = LinkedHashMap<String, PlotFrame>()
    private var generation = 0
    private val assets = PlotMeshAssets()
    private val meshQueue = Executors.newSingleThreadExecutor()
    fun cachedMesh(key: String): MeshFrame? = assets.frame(key)
    /** The view the models now arriving are for (MeshDisk's slot), set by `cached` */
    @Volatile private var slot = ""

    // The view on show: the hub's keys of the plots it shows (`viewer.watch` answers them), null while its watch is on its way.
    // A plot for another key came late for a view that was left and is dropped; one that comes before the answer waits for it. Main thread.
    private class Parked(val o: Map<String, Any?>?, val f: PlotFrame?)
    // a newer plot or model replaces the parked one of its key; a model's parts all wait, in order
    private val gate = ViewGate<Parked> { a, b -> (a.f != null && b.f != null) || sameKind(a.o, b.o) }
    /** This view's cached model (MeshDisk), drawn once the hub names its key among the view's */
    private var disk: Map<String, Any?>? = null
    private fun wanted(key: String): Boolean? = gate.wanted(key)
    private fun park(key: String, o: Map<String, Any?>?, f: PlotFrame?) { gate.park(key, Parked(o, f)) }

    /** A viewer switches (a tab, a file, a thread): what the last one showed goes at once, plots for it are dropped from now on, and the
     *  view's own cached model (`slot`: hub, thread, kind, path) waits to be named. Returns `viewer.watch {kept}` ("" for no cached model). */
    class Begun(val kept: String, val serial: Int)
    fun begin(slot: String): Begun {
        stopRecovery(); this.slot = slot
        val serial = gate.begin(); frame = null; mesh = null; parts.reset() // the last view's parts go with its model
        assets.issue("", assets.epoch()) // a model still decoding for the last view is not shown
        disk = if (slot.isEmpty()) null else MeshDisk.load(slot)
        val o = disk ?: return Begun("", serial)
        return Begun((o["key"] as String) + "\t" + PlotMesh.id(o["mesh"] as ByteArray), serial)
    }
    /** The hub named the view's plots: what waited for them is shown, the rest dropped; the cached model shows if it is of this view's file. */
    fun shown(keys: List<String>, serial: Int) {
        if (serial != gate.serial) return // the answer for a viewer that was left
        val waiting = gate.shown(keys, serial)
        recovering.toList().forEach { retry(it) } // a patch lost before the answer
        for (p in waiting) { if (p.f != null) show(p.f) else if (p.o != null) route(p.o) }
        disk?.let { o -> val key = o["key"] as String; if (gate.wanted(key) == true && mesh?.key != key) showDisk(o, key) }
        disk = null
    }
    /** The watch failed (no hub): the view's own cached model is all there is to show. */
    fun failed(serial: Int) {
        if (serial != gate.serial) return
        gate.stop()
        disk?.let { o -> val key = o["key"] as String; gate.shown(listOf(key)); showDisk(o, key) }
        disk = null
    }
    private fun showDisk(o: Map<String, Any?>, key: String) {
        val bytes = o["mesh"] as ByteArray
        val n = o.int("n")
        val ticket = assets.issue(key, assets.epoch()) ?: return
        val gen = generation
        meshQueue.execute {
            if (!assets.current(key, ticket)) return@execute
            val cached = assets.same(key, n, bytes)
            val m = cached ?: runCatching { PlotMesh.decode(o) { !assets.current(key, ticket) } }.getOrNull() ?: return@execute
            if (cached == null) assets.put(key, n, bytes, m, ticket)
            main.post { if (gen == generation && assets.current(key, ticket)) mesh = MeshFrame(key, m, "", System.currentTimeMillis()) }
        }
    }
    /** A plot as JSON (the data socket's own frames: `{t:"plot", key, none}`, why a view has nothing to show). Main thread. */
    fun receiveJSON(o: org.json.JSONObject) { if (o.has("none")) route(mapOf("key" to o.optString("key"), "none" to o.optString("none"), "fam" to o.optString("fam"))) }
    fun cachedFrame(key: String): PlotFrame? = frame?.takeIf { it.key == key } ?: splitFrames[key]
    private fun keepFrame() {
        val f = frame ?: return
        splitFrames.remove(f.key)
        splitFrames[f.key] = f
        while (splitFrames.size > 3) splitFrames.remove(splitFrames.keys.first())
    }
    private val main = Handler(Looper.getMainLooper())
    // one plot at a time, in arrival order; its new chunks decode side by side
    private val queue = Executors.newSingleThreadExecutor()
    private val pool = Executors.newFixedThreadPool(maxOf(2, Runtime.getRuntime().availableProcessors() - 1))

    // a new connection holds nothing
    fun reset() {
        generation += 1; stopRecovery(); disk = null
        assets.reset()
        held.clear(); queue.execute { model.clear() }
        parts.reset()
        splitFrames.clear()
        frame = null
        mesh = null
        gate.stop()
    }

    @Suppress("UNCHECKED_CAST")
    fun receive(b: ByteArray) {
        val gen = generation
        queue.execute {
            var o = runCatching { Cbor.decode(b) as? Map<String, Any?> }.getOrNull() ?: return@execute
            val key = o["key"] as? String ?: ""
            val whole = model.take(b, o)
            if (whole == null) { main.post { if (gen == generation) lost(key) }; return@execute }
            if (whole !== b) o = runCatching { Cbor.decode(whole) as? Map<String, Any?> }.getOrNull() ?: return@execute
            val fam = (o["fam"] as? String)?.takeIf { it.isNotEmpty() } ?: key
            // a 3D model: with its parts (2) or the board alone (3)
            val solid = key.startsWith("2|") || key.startsWith("3|") || key.startsWith("4|")
            // a note about the model (parts with no 3D model) is not a model
            if (o["none"] is String || solid) {
                // a model's other frames (its parts streaming in after it, `parts`/`part`) pass the same gate to `more`; a bare note does not
                if (solid && o["none"] == null && o["mesh"] == null && o["parts"] == null && o["part"] == null) return@execute
                main.post { if (gen == generation) route(o) }
                return@execute
            }
            val base = o["base"] as? String ?: ""
            val refs = o["cs"] as? List<Any?> ?: emptyList()
            val hashes = refs.mapIndexedNotNull { i, r ->
                ((r as? Map<String, Any?>)?.get("h") as? String)?.takeIf { it.isNotEmpty() }?.let { i to it }
            }
            val jobs = refs.mapIndexedNotNull { i, r -> (r as? Map<String, Any?>)?.let { obj -> i to Callable { PlotChunk.decode(obj) } } }
            val done = pool.invokeAll(jobs.map { it.second })
            val decoded = HashMap<Int, PlotChunk>()
            jobs.forEachIndexed { k, (i, _) -> decoded[i] = done[k].get() }
            val box = (o["box"] as? List<*>)?.map { ((it as? Long) ?: 0L).toFloat() }?.toFloatArray() ?: FloatArray(0)
            val edge = (o["edge"] as? List<*>)?.map { ((it as? Long) ?: 0L).toFloat() }?.toFloatArray() ?: FloatArray(0)
            val thick = ((o["thick"] as? Long) ?: 1600L).toFloat()
            // the main thread keeps arrival order: each plot applies to the one before
            main.post {
                if (gen != generation) return@post
                for ((i, h) in hashes) decoded[i]?.name = h
                val named = kept2D.take(hashes.mapNotNull { (i, h) -> decoded[i]?.let { h to it } }, refs.filterIsInstance<String>())
                val from = held.of(base, o["baseId"] as? String)
                val all = ArrayList<PlotChunk>(refs.size)
                for (i in refs.indices) {
                    val c = decoded[i]
                        ?: (refs[i] as? Long)?.let { k -> if (k in 0L until from.size.toLong()) from[k.toInt()] else null }
                        ?: (refs[i] as? String)?.let { h -> named[h] }
                    if (c != null) all.add(c)
                }
                val f = if (all.size != refs.size) {
                    // A shortened picture would shift every subsequent pick and delta index.
                    held.keep(key, emptyList())
                    PlotFrame(key, box, edge, thick, emptyList(), emptySet(), Msg.ios_plot_badref, System.currentTimeMillis(), fam, badReference = true)
                } else {
                    held.keep(key, all, o["plotId"] as? String ?: "")
                    kept2D.picture(key, all.mapNotNull { c -> c.name.ifEmpty { null } })
                    PlotFrame(key, box, edge, thick, all, decoded.keys, "", System.currentTimeMillis(), fam)
                }
                when (wanted(key)) { true -> show(f); null -> park(key, null, f); false -> {} }
            }
        }
    }

    /** A model or a plot's absence, on the main thread: for the view on show, waiting for it, or dropped */
    private fun route(o: Map<String, Any?>) {
        val key = o["key"] as? String ?: ""
        if (isModel(o)) recovering.remove(key)
        when (wanted(key)) { null -> { park(key, o, null); return }; false -> return; true -> {} }
        val fam = (o["fam"] as? String)?.takeIf { it.isNotEmpty() } ?: key
        val solid = key.startsWith("2|") || key.startsWith("3|") || key.startsWith("4|")
        if (solid && o["none"] == null && !isModel(o)) { more?.invoke(key, o); return } // parts after (or without) the model: for the view on show only (a `part` has a mesh of its own, and is not the model)
        val gen = generation; val slot = slot
        val onShow = mesh?.takeIf { it.key == key }?.mesh; val exact = assets.frame(key)?.mesh
        val rough = isRough(o)
        if (rough && (exact != null || onShow?.rough == false)) return // a model is there already: it has more detail
        val ticket = if (solid) assets.issue(key, assets.epoch()) ?: return else 0L
        val previous = if (solid) exact ?: onShow else null
        fun said(why: String) = if (previous == null) why else if (previous.rough) Msg.gpui_c_solid_rough(why) else Msg.android_mesh_previous(why)
        val why = o["none"] as? String
        if (why != null) {
            if (solid) { mesh = MeshFrame(key, previous, said(why), System.currentTimeMillis()); return }
            held.keep(key, emptyList())
            frame = PlotFrame(key, FloatArray(0), FloatArray(0), 0f, emptyList(), emptySet(), why, System.currentTimeMillis(), fam)
            keepFrame(); return
        }
        parts.reset() // a new board mesh: its parts come again after it
        // (over the rough picture nothing changes until the model is ready)
        if (previous?.rough != true) mesh = MeshFrame(key, previous, said(Msg.android_mesh_decoding), System.currentTimeMillis(), decoding = true)
        meshQueue.execute meshJob@ {
            if (!assets.current(key, ticket)) return@meshJob
            val bytes = o["mesh"] as? ByteArray ?: ByteArray(0)
            val n = o.int("n")
            val result = runCatching { assets.same(key, n, bytes) ?: PlotMesh.decode(o) { !assets.current(key, ticket) } }
            if (!assets.current(key, ticket)) return@meshJob
            val m = result.getOrNull()
            if (m == null && rough) return@meshJob // the model itself is on its way
            val bad = if (result.exceptionOrNull() is OutOfMemoryError) Msg.viewer_detail_memory else Msg.android_mesh_bad
            if (m != null && !rough) { assets.put(key, n, bytes, m, ticket); MeshDisk.save(slot, key, n, (o["box3"] as? List<*>)?.map { (it as? Long) ?: 0L }.orEmpty(), bytes) }
            main.post {
                if (gen != generation || !assets.current(key, ticket)) return@post
                mesh = MeshFrame(key, m ?: previous,
                    if (m != null) "" else said(bad), System.currentTimeMillis())
            }
        }
    }

    companion object {
        /** A model's part frames (`parts`, `part`): a `part` carries a `mesh` of its own, so a mesh alone does not make a frame the model. */
        fun isPart(o: Map<String, Any?>?): Boolean = o != null && (o["part"] != null || o["parts"] != null)
        /** The board's own model: a mesh, and not a part's. */
        fun isModel(o: Map<String, Any?>?): Boolean = o != null && o["mesh"] != null && !isPart(o)
        /** A STEP's rough first picture, asked for with `levels`. */
        fun isRough(o: Map<String, Any?>?): Boolean = isModel(o) && o!!["level"] == 0L
        /** Two parked frames of one key the later replaces: two models (parts all wait, in order). */
        fun sameKind(a: Map<String, Any?>?, b: Map<String, Any?>?): Boolean = isModel(a) && isModel(b)
        private fun isAbsPath(p: String): Boolean =
            p.startsWith("/") || p.startsWith("\\\\") ||
                (p.length >= 3 && ((p[0] in 'A'..'Z') || (p[0] in 'a'..'z')) && p[1] == ':' && (p[2] == '/' || p[2] == '\\'))
        /** Whether a view has a 2D plot: a board's 3D model comes with the board beside it, a part's (a STEP) with none. */
        fun shows2D(kind: String, path: String): Boolean = when (kind) {
            "board", "schematic", "gerbers", "split" -> true
            "3d", "3d-bare", "3d-full" -> path.isEmpty() || path.endsWith(".kicad_pcb")
            else -> false
        }
        /** The pages whose last picture a watch may name pieces of: the first part of the plot's key (0 board, 1 schematic), the project (its
         *  threads show the same boards) and the file. A board's page and its 3D are one; the hub shows Gerbers as a board, on a page of their own. */
        fun pages(kind: String, project: String, path: String, board: String): List<String> = when (kind) {
            "split" -> listOf("1|$project|$path", "0|$project|$board")
            "schematic" -> listOf("1|$project|$path"); "gerbers" -> listOf("0|$project|$path|gerbers"); else -> listOf("0|$project|$path")
        }
        /** The keys a view shows by the hub's rule (kicad/watch.rs `key`), for a hub that does not answer them. */
        fun keys(kind: String, root: String, path: String): List<String> {
            val p = if (path.isEmpty() || isAbsPath(path)) path else "$root/$path"
            fun k(n: Int, q: String) = "$n|$root|$q"
            return when (kind) {
                "board" -> listOf(k(0, p)); "schematic" -> listOf(k(1, p))
                "3d" -> listOf(k(2, p), k(0, p)); "3d-bare" -> listOf(k(3, p), k(0, p)); "3d-full" -> listOf(k(4, p), k(0, p))
                "split" -> listOf(k(1, p), k(0, ""), k(2, "")); else -> emptyList()
            }
        }
        // a plot frame: a map whose first key is 1 ("t") and value "plot"
        fun isPlot(b: ByteArray) = b.size > 7 && (b[0].toInt() and 255) in 0xA0..0xB7 && b[1].toInt() == 1 &&
            b[2].toInt() == 0x64 && b[3].toInt() == 0x70 && b[4].toInt() == 0x6C && b[5].toInt() == 0x6F && b[6].toInt() == 0x74
    }
}
