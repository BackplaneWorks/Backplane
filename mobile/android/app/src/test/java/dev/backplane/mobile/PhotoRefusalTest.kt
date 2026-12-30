package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class PhotoRefusalTest {
    @Test fun photoRefusal() {
        val src = File("src/main/java/dev/backplane/mobile/DataClient.kt").readText()
        val failure = src.substringAfter("private fun notDelivered(").substringBefore("// ---- the outbox")
        assertTrue(failure.contains("if (images.isNotEmpty()) cid !in inLane"))
        val restore = failure.substringAfter("if (!taken) {").substringBefore("}")
        assertTrue(restore.contains("restorePendingAttachments(tid, images, emptyList())"))
        assertTrue(restore.contains("refused(tid, text,"))
        val store = PendingAttachmentStore()
        val first = ByteArray(1)
        val photos = List(4) { ByteArray(2) }
        store.pendingImages("A").add(first)
        store.restorePendingAttachments("A", photos, emptyList())
        assertEquals(listOf(first) + photos.take(3), store.pendingImages("A").toList())
        assertTrue(store.pendingImages("B").isEmpty())
    }
}
