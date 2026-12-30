package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class ComposerOwnerTest {
    @Test fun composerOwner() {
        val src = File("src/main/java/dev/backplane/mobile/DataClient.kt").readText()
        val send = src.substringAfter("fun send(tid:").substringBefore("fun startReply")
        assertFalse(send.contains("setDraft(tid,"))
        assertFalse(send.contains("fields[tid] ="))
        assertFalse(send.contains("replying = replying - tid"))
        val view = File("src/main/java/dev/backplane/mobile/DataViews.kt").readText()
        val press = view.substringAfter("DataClient.send(id, text, imgs").substringBefore("stick = true")
        assertTrue(press.contains("DataClient.dropReply(id)"))
        assertTrue(press.contains("if (DataClient.field(id).text == text) put(\"\")"))
    }
}
