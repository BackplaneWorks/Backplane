package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class FileSaveSnapshotTest {
    @Test fun fileSaveSnapshot() {
        val src = File("src/main/java/dev/backplane/mobile/DataViewer.kt").readText()
        val save = src.substringAfter("fun save(over: Boolean)").substringBefore("busy = false")
        assertTrue(save.substringBefore("scope.launch").contains("val sent = text.text"))
        assertTrue(save.contains("DataClient.fileSave(thread.id, path, sent, sha)"))
        assertTrue(save.contains("l.copy(text = sent, sha = r.sha)"))
        assertTrue(save.contains("saved(sent.toByteArray())"))
        assertTrue(save.contains("if (text.text == sent)"))
    }
}
