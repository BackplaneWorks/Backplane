package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class RenderRetryTest {
    @Test fun renderRetry() {
        val src = File("src/main/java/dev/backplane/mobile/RenderSheet.kt").readText()
        val change = src.substringAfter("\"changed\" ->").substringBefore("request++")
        assertTrue(change.contains("changedRevision = reply.optString(\"revision\")"))
        assertTrue(src.contains("val attempted = changedRevision"))
        assertTrue(src.contains("if (phase == \"failed\") attempted ?: previous else previous"))
        assertTrue(src.substringAfter("catch (_: Exception)").contains("revision = attempted ?: previous"))
    }
}
