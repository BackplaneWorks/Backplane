package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class CommandDraftTest {
    @Test fun commandDraft() {
        val src = File("src/main/java/dev/backplane/mobile/DataViews.kt").readText()
        val command = src.substringAfter("fun runCommand()").substringBefore("var commandAnswer")
        assertTrue(command.contains("if (DataClient.field(id).text == draft) put(next)"))
        assertFalse(command.substringAfter("DataClient.runCommand(").contains("put("))
        assertTrue(command.contains("replaceCommand(r.optString(\"text\"))"))
        assertTrue(src.contains("if (DataClient.field(id).text == original) put(\"\")"))
    }
}
