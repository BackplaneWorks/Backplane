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
