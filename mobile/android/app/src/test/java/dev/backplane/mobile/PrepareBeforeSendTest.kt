package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class PrepareBeforeSendTest {
    @Test fun prepareBeforeSend() {
        val src = File("src/main/java/dev/backplane/mobile/DataViews.kt").readText()
        val store = PendingAttachmentStore()
        val a = kotlinx.coroutines.Job()
        val b = kotlinx.coroutines.Job()
        store.trackUpload("thread", a)
        store.trackUpload("thread", b)
        b.cancel()
        assertTrue(store.hasActiveUploads("thread"))
        assertFalse(store.hasActiveUploads("other"))
        a.complete()
        assertFalse(store.hasActiveUploads("thread"))
        assertTrue(src.contains("uploading.isNotEmpty() || DataClient.hasActiveUploads(id)"))
        assertTrue(src.substringBefore("thread.send\"").contains("!DataClient.hasActiveUploads(id)"))
        assertTrue(src.contains("DataClient.trackUpload(box, it)"))
        assertTrue(src.contains("!starting && !DataClient.hasActiveUploads(box)"))
    }
}
