package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VideoMediaTest {
    @Test
    fun recognizesVideoExtensionsAndMimes() {
        assertTrue(VideoMedia.isVideoName("clip.mp4"))
        assertTrue(VideoMedia.isVideoName("demo.MOV"))
        assertTrue(VideoMedia.isVideoName("screen.m4v"))
        assertTrue(VideoMedia.isVideoName("capture.webm"))
        assertTrue(VideoMedia.isVideoName("phone.3gp"))
        assertFalse(VideoMedia.isVideoName("photo.jpg"))
        assertFalse(VideoMedia.isVideoName("diagram.png"))
        assertFalse(VideoMedia.isVideoName("spec.pdf"))
        assertFalse(VideoMedia.isVideoName("noext"))

        assertTrue(VideoMedia.isVideoMime("video/mp4"))
        assertTrue(VideoMedia.isVideoMime("video/quicktime"))
        assertTrue(VideoMedia.isVideoMime("VIDEO/WEBM"))
        assertFalse(VideoMedia.isVideoMime("image/png"))
        assertFalse(VideoMedia.isVideoMime(null))
    }

    @Test
    fun formatsDurationMs() {
        assertEquals("", VideoMedia.formatDurationMs(0L))
        assertEquals("", VideoMedia.formatDurationMs(-100L))
        assertEquals("0:09", VideoMedia.formatDurationMs(9_200L))
        assertEquals("1:05", VideoMedia.formatDurationMs(65_000L))
        assertEquals("1:01:01", VideoMedia.formatDurationMs(3_661_000L))
    }

    @Test
    fun buildsInlineFileStreamQuery() {
        val q = VideoMedia.streamQuery("/home/user/attachments/t1/a1-my video.mp4")
        assertNotNull(q)
        assertEquals("path=%2Fhome%2Fuser%2Fattachments%2Ft1%2Fa1-my%20video.mp4&inline=1", q)
        assertNull(VideoMedia.streamQuery(""))
    }
}
