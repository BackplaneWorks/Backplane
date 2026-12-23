package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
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
}
