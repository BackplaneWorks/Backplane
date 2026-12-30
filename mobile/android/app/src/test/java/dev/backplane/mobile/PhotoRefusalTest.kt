package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class PhotoRefusalTest {
    @Test fun photoRefusal() {
        val src = File("src/main/java/dev/backplane/mobile/DataClient.kt").readText()
        val failure = src.substringAfter("private fun notDelivered(").substringBefore("// ---- the outbox")
        assertFalse(failure.contains("sentPhotos.drop(cid)"))
        assertTrue(failure.contains("e is Refused && images.isEmpty()"))
        val retry = failure.substringAfterLast("} else {")
        assertTrue(retry.contains("sentPhotos.notSent(cid, true)"))
        assertTrue(retry.contains("failed = true"))
        assertTrue(retry.contains("sendError ="))
    }
}
