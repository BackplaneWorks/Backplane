package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.hypot
import kotlin.math.sqrt

class PlotCameraControlsTest {

    private fun dot3(a: FloatArray, b: FloatArray) = a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    private fun len3(a: FloatArray) = sqrt(dot3(a, a))
    private fun cross3(a: FloatArray, b: FloatArray) =
        floatArrayOf(a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])

    private fun assertOrthonormal(o: Orbit, eps: Float = 1e-4f) {
        assertEquals("r unit", 1f, len3(o.r), eps)
        assertEquals("u unit", 1f, len3(o.u), eps)
        assertEquals("f unit", 1f, len3(o.f), eps)
        assertEquals("r.u == 0", 0f, dot3(o.r, o.u), eps)
        assertEquals("r.f == 0", 0f, dot3(o.r, o.f), eps)
        assertEquals("u.f == 0", 0f, dot3(o.u, o.f), eps)
        // Right-handed: f x u == r
        val fxu = cross3(o.f, o.u)
        assertEquals("fxu.x", o.r[0], fxu[0], eps)
        assertEquals("fxu.y", o.r[1], fxu[1], eps)
        assertEquals("fxu.z", o.r[2], fxu[2], eps)
        for (v in listOf(o.r, o.u, o.f)) for (x in v) assertTrue("finite", x.isFinite())
    }

    private fun mulMV4(m: FloatArray, v: FloatArray): FloatArray = FloatArray(4) { row ->
        m[0 * 4 + row] * v[0] + m[1 * 4 + row] * v[1] + m[2 * 4 + row] * v[2] + m[3 * 4 + row] * v[3]
    }

    @Test
    fun poleSafePresetsAndAim() {
        for (p in ViewPreset.entries) {
            val o = Orbit(dist = 50_000f, home = 50_000f).preset(p)
            assertOrthonormal(o)
        }
        // Extreme poles ±pi/2 in aim() must never produce NaN or degenerate basis
        val topAim = Orbit().aim(0.3f, (PI / 2.0).toFloat())
        assertOrthonormal(topAim)
        val btmAim = Orbit().aim(0.3f, (-PI / 2.0).toFloat())
        assertOrthonormal(btmAim)

        // Opposite presets flip cleanly
        assertEquals(ViewPreset.BOTTOM, ViewPreset.TOP.opposite())
        assertEquals(ViewPreset.TOP, ViewPreset.BOTTOM.opposite())
        assertEquals(ViewPreset.BACK, ViewPreset.FRONT.opposite())
        assertEquals(ViewPreset.LEFT, ViewPreset.RIGHT.opposite())
    }

    @Test
    fun twoToOneLiftOffHasZeroJumpAndAllowsDeliberateReorbit() {
        val ctrl = TouchCameraController(density = 3f)
        val orbit = Orbit(dist = 100_000f, home = 100_000f).preset(ViewPreset.ISO)
        val p0 = TouchCameraController.Pointer(0, 200f, 400f)
        val p1 = TouchCameraController.Pointer(1, 500f, 400f)

        var t = 1_000_000_000L
        ctrl.onEvent(TouchCameraController.Action.DOWN, listOf(p0), -1, t, orbit, 1080, 2400)
        t += 16_000_000L
        ctrl.onEvent(TouchCameraController.Action.POINTER_DOWN, listOf(p0, p1), 1, t, orbit, 1080, 2400)
        t += 16_000_000L
        // Pinch zoom + pan
        val p0m = TouchCameraController.Pointer(0, 180f, 420f)
        val p1m = TouchCameraController.Pointer(1, 560f, 420f)
        val out2f = ctrl.onEvent(TouchCameraController.Action.MOVE, listOf(p0m, p1m), -1, t, orbit, 1080, 2400)
        assertTrue("2f move changed orbit", out2f.orbitChanged)
        val distAfterPinch = orbit.dist
        assertTrue("pinch zoomed in", distAfterPinch < 100_000f)

        // Snapshot orientation before 2->1 lift-off
        val fBefore = orbit.f.copyOf()
        val rBefore = orbit.r.copyOf()
        val uBefore = orbit.u.copyOf()

        // Lift finger 1
        t += 16_000_000L
        val outLift = ctrl.onEvent(TouchCameraController.Action.POINTER_UP, listOf(p0m, p1m), 1, t, orbit, 1080, 2400)
        assertFalse("POINTER_UP must not mutate orbit", outLift.orbitChanged)
        assertEquals(TouchCameraController.Mode.REANCHOR_2TO1, ctrl.mode)
        assertEquals(0f, outLift.startInertiaX, 1e-6f)
        assertEquals(0f, outLift.startInertiaY, 1e-6f)

        // Sub-slop wobble of remaining finger 0 (< 6dp = 18px) must inject ZERO orbit delta
        t += 16_000_000L
        val p0Wobble = TouchCameraController.Pointer(0, 186f, 424f)
        val outWobble = ctrl.onEvent(TouchCameraController.Action.MOVE, listOf(p0Wobble), -1, t, orbit, 1080, 2400)
        assertFalse("sub-slop wobble must not jump orbit", outWobble.orbitChanged)
        for (i in 0..2) {
            assertEquals("f unchanged on lift-off", fBefore[i], orbit.f[i], 1e-6f)
            assertEquals("r unchanged on lift-off", rBefore[i], orbit.r[i], 1e-6f)
            assertEquals("u unchanged on lift-off", uBefore[i], orbit.u[i], 1e-6f)
        }

        // Deliberate movement past slop (> 18px) smoothly re-enters ORBIT_1F without a jump
        t += 16_000_000L
        val p0Deliberate = TouchCameraController.Pointer(0, 220f, 420f)
        val outReenter = ctrl.onEvent(TouchCameraController.Action.MOVE, listOf(p0Deliberate), -1, t, orbit, 1080, 2400)
        assertEquals(TouchCameraController.Mode.ORBIT_1F, ctrl.mode)
        assertFalse("re-anchor frame itself has zero jump", outReenter.orbitChanged)

        // Next move orbits smoothly
        t += 16_000_000L
        val p0Orbit = TouchCameraController.Pointer(0, 260f, 420f)
        val outOrbit = ctrl.onEvent(TouchCameraController.Action.MOVE, listOf(p0Orbit), -1, t, orbit, 1080, 2400)
        assertTrue("subsequent deliberate drag orbits", outOrbit.orbitChanged)
        assertOrthonormal(orbit)
    }

    @Test
    fun twoFingerTwistDoesNotTiltHorizon() {
        val ctrl = TouchCameraController(density = 2f)
        val orbit = Orbit(dist = 100_000f, home = 100_000f).preset(ViewPreset.FRONT)
        val f0 = orbit.f.copyOf(); val r0 = orbit.r.copyOf(); val u0 = orbit.u.copyOf()

        var t = 1_000_000_000L
        val a0 = TouchCameraController.Pointer(0, 300f, 500f)
        val b0 = TouchCameraController.Pointer(1, 500f, 500f)
        ctrl.onEvent(TouchCameraController.Action.DOWN, listOf(a0), -1, t, orbit, 800, 1200)
        t += 16_000_000L
        ctrl.onEvent(TouchCameraController.Action.POINTER_DOWN, listOf(a0, b0), 1, t, orbit, 800, 1200)
        t += 16_000_000L
        // Rotate fingers 45 deg around midpoint (400, 500) at constant span 200
        val d = (100f * sqrt(2f) * 0.5f)
        val a1 = TouchCameraController.Pointer(0, 400f - d, 500f - d)
        val b1 = TouchCameraController.Pointer(1, 400f + d, 500f + d)
        ctrl.onEvent(TouchCameraController.Action.MOVE, listOf(a1, b1), -1, t, orbit, 800, 1200)

        for (i in 0..2) {
            assertEquals("f unchanged on 2f twist", f0[i], orbit.f[i], 1e-5f)
            assertEquals("r unchanged on 2f twist", r0[i], orbit.r[i], 1e-5f)
            assertEquals("u unchanged on 2f twist", u0[i], orbit.u[i], 1e-5f)
        }
    }

    @Test
    fun inertiaStartsOnFlingAndStopsOnPauseAndConverges() {
        val ctrl = TouchCameraController(density = 2f)
        val orbit = Orbit(dist = 100_000f, home = 100_000f).preset(ViewPreset.ISO)
        var t = 1_000_000_000L
        ctrl.onEvent(TouchCameraController.Action.DOWN, listOf(TouchCameraController.Pointer(0, 100f, 100f)), -1, t, orbit, 800, 1200)
        t += 16_000_000L
        ctrl.onEvent(TouchCameraController.Action.MOVE, listOf(TouchCameraController.Pointer(0, 180f, 120f)), -1, t, orbit, 800, 1200)
        t += 16_000_000L
        val outFling = ctrl.onEvent(TouchCameraController.Action.UP, emptyList(), -1, t, orbit, 800, 1200)
        assertTrue("quick drag emits inertia", hypot(outFling.startInertiaX, outFling.startInertiaY) > 100f)

        // Exponential damping converges below 6 px/s in < 2 seconds
        var vx = outFling.startInertiaX
        var vy = outFling.startInertiaY
        var steps = 0
        while (hypot(vx, vy) > 6f && steps < 180) {
            val k = exp(-6.5f * (1f / 60f))
            vx *= k; vy *= k
            steps++
        }
        assertTrue("inertia converges cleanly", hypot(vx, vy) <= 6f)

        // Pause (> 85ms) before lift emits zero inertia
        t += 500_000_000L
        ctrl.onEvent(TouchCameraController.Action.DOWN, listOf(TouchCameraController.Pointer(0, 100f, 100f)), -1, t, orbit, 800, 1200)
        t += 16_000_000L
        ctrl.onEvent(TouchCameraController.Action.MOVE, listOf(TouchCameraController.Pointer(0, 180f, 120f)), -1, t, orbit, 800, 1200)
        t += 150_000_000L // pause before lift
        val outPause = ctrl.onEvent(TouchCameraController.Action.UP, emptyList(), -1, t, orbit, 800, 1200)
        assertEquals(0f, outPause.startInertiaX, 1e-6f)
        assertEquals(0f, outPause.startInertiaY, 1e-6f)
    }

    @Test
    fun slerpAnimationConvergesCleanlyIncluding180Flip() {
        val from = Orbit(dist = 80_000f, home = 100_000f).preset(ViewPreset.TOP)
        val to = Orbit(dist = 100_000f, home = 100_000f).preset(ViewPreset.BOTTOM)
        val anim = OrbitAnim(from, to, startNs = 0L, durationNs = 260_000_000L)
        for (step in 0..10) {
            val (o, done) = anim.sample(step * 26_000_000L)
            assertOrthonormal(o)
            assertEquals(step == 10, done)
        }
        val (end, done) = anim.sample(260_000_000L)
        assertTrue(done)
        assertEquals(to.dist, end.dist, 1f)
        for (i in 0..2) assertEquals(to.f[i], end.f[i], 1e-4f)
    }

    @Test
    fun orthoAndPerspMatchScreenScaleAtPivot() {
        val persp = Orbit(pivot = floatArrayOf(10_000f, -20_000f, 5_000f), dist = 120_000f, home = 120_000f, orthographic = false).preset(ViewPreset.ISO)
        val ortho = persp.copy().also { it.orthographic = true }

        assertEquals("unit(h) identical", persp.unit(2000), ortho.unit(2000), 1e-6f)

        val aspect = 0.5f
        val mp = persp.mvp(aspect)
        val mo = ortho.mvp(aspect)

        // Point offset on pivot plane (world board coords have y flipped by scaleM(1,-1,1))
        val t = persp.target()
        val worldPt = floatArrayOf(
            t[0] + persp.r[0] * 5_000f + persp.u[0] * 3_000f,
            -(t[1] + persp.r[1] * 5_000f + persp.u[1] * 3_000f),
            t[2] + persp.r[2] * 5_000f + persp.u[2] * 3_000f,
            1f,
        )
        val cp = mulMV4(mp, worldPt)
        val co = mulMV4(mo, worldPt)
        val pNdcX = cp[0] / cp[3]; val pNdcY = cp[1] / cp[3]
        val oNdcX = co[0] / co[3]; val oNdcY = co[1] / co[3]
        assertEquals("NDC X matches at pivot plane", pNdcX, oNdcX, 1e-4f)
        assertEquals("NDC Y matches at pivot plane", pNdcY, oNdcY, 1e-4f)
        assertEquals("ortho w == 1", 1f, co[3], 1e-5f)
        assertTrue("persp w > 1", cp[3] > 1f)
    }

    private fun appendBox(verts: Floats, colors: ArrayList<Int>, x0: Float, y0: Float, z0: Float, x1: Float, y1: Float, z1: Float, color: Int) {
        val p = arrayOf(
            floatArrayOf(x0, y0, z0), floatArrayOf(x1, y0, z0), floatArrayOf(x1, y1, z0), floatArrayOf(x0, y1, z0),
            floatArrayOf(x0, y0, z1), floatArrayOf(x1, y0, z1), floatArrayOf(x1, y1, z1), floatArrayOf(x0, y1, z1),
        )
        val faces = arrayOf(
            intArrayOf(0, 1, 2, 3), intArrayOf(4, 5, 6, 7),
            intArrayOf(0, 1, 5, 4), intArrayOf(1, 2, 6, 5),
            intArrayOf(2, 3, 7, 6), intArrayOf(3, 0, 4, 7),
        )
        for (f in faces) {
            val a = p[f[0]]; val b = p[f[1]]; val d = p[f[2]]
            val ux = b[0] - a[0]; val uy = b[1] - a[1]; val uz = b[2] - a[2]
            val vx = d[0] - a[0]; val vy = d[1] - a[1]; val vz = d[2] - a[2]
            var nx = uy * vz - uz * vy; var ny = uz * vx - ux * vz; var nz = ux * vy - uy * vx
            val l = sqrt(nx * nx + ny * ny + nz * nz)
            nx /= l; ny /= l; nz /= l
            for (k in intArrayOf(0, 1, 2, 0, 2, 3)) {
                val q = p[f[k]]
                verts.add(q[0], q[1], q[2], nx, ny, nz)
                colors.add(color)
            }
        }
    }

    @Test
    fun connectedComponentsSplitSameColorBodiesAndExtractSharpEdges() {
        val v = Floats()
        val c = ArrayList<Int>()
        val sameBlue = 0x3366CC
        // Two spatially separate SAME-COLOR cubes + one red + one green
        appendBox(v, c, 0f, 0f, 0f, 10_000f, 10_000f, 10_000f, sameBlue)
        appendBox(v, c, 30_000f, 0f, 0f, 40_000f, 10_000f, 10_000f, sameBlue)
        appendBox(v, c, 0f, 30_000f, 0f, 10_000f, 40_000f, 10_000f, 0xCC3333)
        appendBox(v, c, 30_000f, 30_000f, 0f, 40_000f, 40_000f, 10_000f, 0x33AA55)

        val (bodies, packed, edges) = PlotMesh.analyzeBodiesAndEdges(v.array(), c.toIntArray())
        assertEquals("4 spatially distinct bodies (including 2 same-color)", 4, bodies.size)
        val blueBodies = bodies.filter { it.color == sameBlue }
        assertEquals("2 independent same-color bodies", 2, blueBodies.size)
        assertNotEquals("distinct body ids", blueBodies[0].id, blueBodies[1].id)
        for (b in bodies) {
            assertEquals("12 tris per cube", 12, b.triCount)
            assertEquals("36 verts per cube", 36, b.vertCount)
            // A cube has 12 sharp 90-deg edges (24 line vertices), zero coplanar face diagonals
            assertEquals("12 sharp edges (24 verts) per cube", 24, b.edgeCount)
        }
        assertEquals(4 * 36 * 9, packed.size)
        assertEquals(4 * 24 * 3, edges.size)
    }

    @Test
    fun doubleTapCancelsPendingSingleTapAndTriggersFit() {
        val ctrl = TouchCameraController(density = 3f)
        val orbit = Orbit(dist = 100_000f, home = 100_000f).preset(ViewPreset.ISO)
        val pt = TouchCameraController.Pointer(0, 500f, 1000f)

        var t = 1_000_000_000L
        ctrl.onEvent(TouchCameraController.Action.DOWN, listOf(pt), -1, t, orbit, 1080, 2400)
        t += 50_000_000L
        val tap1 = ctrl.onEvent(TouchCameraController.Action.UP, emptyList(), -1, t, orbit, 1080, 2400)
        assertTrue("first tap queues deferred singleTap", tap1.singleTap != null)
        assertFalse("first tap is not doubleTap", tap1.doubleTap)

        // Second tap DOWN within 260ms cancels pending single-tap pick
        t += 120_000_000L
        val tap2Down = ctrl.onEvent(TouchCameraController.Action.DOWN, listOf(pt), -1, t, orbit, 1080, 2400)
        assertTrue("second tap DOWN cancels pending pick/inertia", tap2Down.cancelInertiaAndAnim)

        t += 50_000_000L
        val tap2Up = ctrl.onEvent(TouchCameraController.Action.UP, emptyList(), -1, t, orbit, 1080, 2400)
        assertTrue("second tap triggers doubleTap Fit", tap2Up.doubleTap)
        assertEquals("second tap emits no singleTap", null, tap2Up.singleTap)
    }
}
