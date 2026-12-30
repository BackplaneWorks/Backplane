package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class SettingsTypedTest {
    @Test fun settingsTyped() {
        val src = File("src/main/java/dev/backplane/mobile/DataVoiceViews.kt").readText()
        assertNull(machinesClearField("secret-save", "@signin-sync", false))
        assertEquals("sicode", machinesClearField("secret-save", "@signin-sync", true))
        val row = src.substringAfter("internal fun PageRows(").substringBefore("internal fun PlainRow")
        assertTrue(row.contains("if (typed[it] == sent[it]) typed.remove(it)"))
    }
}
