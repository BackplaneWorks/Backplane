package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class VideoStartTest {
    @Test fun videoStart() {
        val src = File("src/main/java/dev/backplane/mobile/DataViews.kt").readText()
        val start = src.substringAfter("if (pendingVideos.isEmpty())").substringBefore("created(t.id)")
        val before = start.substringBefore("scope.launch")
        assertTrue(before.contains("val words = text"))
        assertTrue(before.contains("val pictures = pending.toList()"))
        assertTrue(before.contains("val videos = pendingVideos.toList()"))
        assertTrue(start.contains("DataClient.send(t.id, words, pictures, files = uploaded)"))
        assertTrue(start.contains("DataClient.boxSent(box, words)"))
    }
}
