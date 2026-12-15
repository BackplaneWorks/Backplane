package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class PictureDecodeTest {
    @Test fun boardExportsAreSampledBeforeDrawing() {
        for ((w, h) in listOf(10800 to 8594, 10800 to 11314, 10800 to 9491, 13792 to 8578)) {
            val small = PictureDecode.sample(w, h, PictureDecode.PREVIEW)!!
            val large = PictureDecode.sample(w, h, PictureDecode.VIEWER)!!
            assertTrue(small > large)
            assertTrue(large > 1)
            assertTrue((w + large - 1) / large * ((h + large - 1) / large) <= 8_000_000)
        }
    }

    @Test fun boundsAndPowerOfTwoRounding() {
        assertEquals(1, PictureDecode.sample(1432, 896, PictureDecode.VIEWER))
        assertEquals(1, PictureDecode.sample(1200, 900, PictureDecode.PREVIEW))
        assertEquals(2, PictureDecode.sample(1400, 1400, PictureDecode.PREVIEW))
        assertEquals(4, PictureDecode.sample(2801, 1, PictureDecode.PREVIEW))
        assertEquals(2, PictureDecode.sample(4000, 4000, PictureDecode.VIEWER))
        assertNull(PictureDecode.sample(0, 100, PictureDecode.VIEWER))
        assertNull(PictureDecode.sample(100, -1, PictureDecode.VIEWER))
        for (n in listOf(1, 1200, 1400, 4096, 65536, Int.MAX_VALUE)) {
            for (m in listOf(1, 2250, 4800, Int.MAX_VALUE)) {
                val s = PictureDecode.sample(n, m, PictureDecode.VIEWER)!!
                assertEquals(0, s and (s - 1))
                val x = (n - 1) / s + 1
                val y = (m - 1) / s + 1
                assertTrue(x <= 4096 && y <= 4096 && x.toLong() * y <= 8_000_000)
            }
        }
    }

    @Test fun liveFileMustBeOneExactViewableLinkWithinBudget() {
        val link = DFileLink("/project/large.png", "large.png", 9_542_923, "view")
        assertSame(link, replyPictureFile(link.path, listOf(link)))
        assertNull(replyPictureFile("/other/large.png", listOf(link)))
        assertNull(replyPictureFile(link.path, listOf(link, link)))
        for (file in listOf(link.copy(open = "download"), link.copy(size = 0),
                link.copy(size = (24L shl 20) + 1), link.copy(path = "large.png", absPath = link.path))) {
            assertNull(replyPictureFile(link.path, listOf(file)))
        }
    }
}
