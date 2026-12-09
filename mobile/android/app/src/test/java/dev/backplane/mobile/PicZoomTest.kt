package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Test

class PicZoomTest {
    private val e = 0.001f

    @Test fun fitsWidePictureToWidth() {
        val (w, h) = PicZoom.fitted(1000f, 2000f, 400, 200)
        assertEquals(1000f, w, e); assertEquals(500f, h, e)
    }

    @Test fun fittedPictureDoesNotPan() {
        val v = PicZoom.step(PicZoom.View(), 500f, 1000f, 1f, 300f, 300f, 1000f, 2000f, 1000f, 500f)
        assertEquals(PicZoom.View(), v)
    }

    @Test fun zoomKeepsThePointUnderTheFingers() {
        // pinch 2x about a point 100 px right of the centre: that point stays put, so the picture moves left 100 px
        val v = PicZoom.step(PicZoom.View(), 600f, 1000f, 2f, 0f, 0f, 1000f, 2000f, 1000f, 500f)
        assertEquals(2f, v.scale, e); assertEquals(-100f, v.x, e); assertEquals(0f, v.y, e)
    }

    @Test fun panStopsAtThePicturesEdges() {
        val z = PicZoom.View(3f)
        val v = PicZoom.step(z, 500f, 1000f, 1f, 5000f, 5000f, 1000f, 2000f, 1000f, 500f)
        // 3000 px wide in a 1000 box: 1000 of room each way; 1500 tall in a 2000 box: stays centred
        assertEquals(1000f, v.x, e); assertEquals(0f, v.y, e)
    }

    @Test fun zoomIsBoundedOneToMax() {
        assertEquals(1f, PicZoom.step(PicZoom.View(), 0f, 0f, 0.2f, 0f, 0f, 100f, 100f, 100f, 100f).scale, e)
        assertEquals(PicZoom.MAX, PicZoom.step(PicZoom.View(5f), 50f, 50f, 4f, 0f, 0f, 100f, 100f, 100f, 100f).scale, e)
    }

    @Test fun doubleTapZoomsInThenBackToFitted() {
        val inV = PicZoom.doubleTap(PicZoom.View(), 50f, 50f, 100f, 100f, 100f, 100f)
        assertEquals(PicZoom.DOUBLE_TAP, inV.scale, e)
        assertEquals(PicZoom.View(), PicZoom.doubleTap(inV, 10f, 10f, 100f, 100f, 100f, 100f))
    }
}
