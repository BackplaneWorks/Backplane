package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class ReplayEditTest {
    @Test fun replayEdit() {
        val src = File("src/main/java/dev/backplane/mobile/DataClient.kt").readText()
        val queue = Outbox().push("A", "t", "one", "id").push("A", "t", "two", "next")
        assertEquals(listOf("next"), queue.rows("A", "t", setOf("id")).map { it.msg })
        assertEquals("id", queue.next("A")?.clientId)
        assertTrue(src.contains("outbox.rows(it, tid, going + replaying)"))
        assertTrue(src.contains("b.value in going || b.value in replaying) return"))
        assertTrue(src.contains("finally { replaying = replaying - it.clientId }"))
        assertTrue(src.contains("if (id in going || id in replaying)"))
    }
}
