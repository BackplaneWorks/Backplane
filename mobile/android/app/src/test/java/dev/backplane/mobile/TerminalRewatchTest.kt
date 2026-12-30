package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class TerminalRewatchTest {
    @Test fun terminalRewatch() {
        val src = File("src/main/java/dev/backplane/mobile/TermClient.kt").readText()
        val watch = src.substringAfter("fun watch(key:").substringBefore("fun unwatch(key:")
        assertFalse(watch.contains("if (refs[key] != 1) return"))
        assertTrue(watch.contains("scope.launch { fetch(key, \"term.watch\", true) }"))
        assertTrue(watch.contains("if (key in reading) { if (refs[key] == 1) rewatch.add(key)"))
        assertTrue(src.contains("refs.remove(key); rewatch.remove(key)"))
        val completed = src.substringAfter("finally { reading.remove(key) }").substringBefore("fun push(")
        assertTrue(completed.contains("if (rewatch.remove(key) && key in refs)"))
        assertTrue(completed.contains("fetch(key, \"term.watch\", true)"))
    }
}
