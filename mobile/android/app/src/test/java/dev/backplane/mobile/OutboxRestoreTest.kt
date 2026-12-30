package dev.backplane.mobile

import java.nio.file.Files
import org.junit.Assert.*
import org.junit.Test

class OutboxRestoreTest {
    private val old = Outbox().push("A", "t", "first", "1").push("B", "u", "second", "2").push("A", "t", "third", "3")

    @Test fun diskGoesFirstButNewerCopyWins() {
        val fresh = Outbox().push("A", "t", "replacement", "3").push("A", "t", "last", "4")
        val merged = fresh.restored(old, emptySet())
        assertEquals(listOf("first", "second", "replacement", "last"), merged.items.map { it.text })
        assertEquals(merged, merged.restored(old, emptySet()))
    }

    @Test fun forgettingAndUnpairingApplyToDisk() {
        assertEquals(old.forget("A"), Outbox().restored(old, setOf("A")))
        assertEquals(Outbox(), Outbox().restored(old, setOf("A", "B")))
        assertEquals(old, Outbox().restored(old, emptySet()))
    }

    @Test fun badRowDoesNotHideGoodRows() {
        val dir = Files.createTempDirectory("mixed").toFile()
        try {
            val file = dir.resolve("queue")
            val mixed = org.json.JSONObject(old.encode())
            mixed.getJSONArray("items").getJSONObject(1).remove("text")
            val raw = mixed.toString()
            file.writeText(raw)
            var copied = false
            assertEquals(old.forget("B"), Outbox.readFile(file) { copied = it })
            assertTrue(copied)
            assertEquals(raw, file.readText())
            assertEquals(raw, dir.listFiles()!!.single { it != file }.readText())
        } finally { dir.deleteRecursively() }
    }

    @Test fun preserveUnreadableBytesButDoNotBackUpMissingFiles() {
        val dir = Files.createTempDirectory("outbox").toFile()
        try {
            val file = dir.resolve("queue")
            assertEquals(Outbox(), Outbox.readFile(file))
            assertTrue(dir.listFiles()!!.isEmpty())
            file.writeText(old.encode())
            assertEquals(old, Outbox.readFile(file))
            file.writeText("{broken")
            assertEquals(Outbox(), Outbox.readFile(file))
            assertFalse(file.exists())
            assertEquals("{broken", dir.listFiles()!!.single().readText())
        } finally { dir.deleteRecursively() }
    }

    @Test fun waitForRestoreBeforeWritingOrSending() {
        val src = java.io.File("src/main/java/dev/backplane/mobile/DataClient.kt").readText()
        assertTrue(src.contains("if (outboxRead.isCompleted) writeOutbox()"))
        assertTrue(src.contains("if (!outboxRead.isCompleted || flushing) return"))
        assertTrue(src.contains("!outboxRead.isCompleted || conn != Conn.ONLINE || outbox.next"))
        val restore = src.substringAfter("outbox = outbox.restored(").substringBefore("// while threads work")
        assertTrue(restore.indexOf("outboxRead.complete(Unit)") > restore.indexOf("writeOutbox()"))
        assertTrue(restore.contains("if (conn == Conn.ONLINE) flushOutbox(gen)"))
    }
}
