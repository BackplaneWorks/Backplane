package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.util.concurrent.CyclicBarrier
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

class ShareSnapshotTest {
    @get:Rule val cache = TemporaryFolder()

    private fun stage(text: String, name: String = "HP-42.pdf") =
        text.byteInputStream().use { shareSnapshot(cache.root, name, it) }

    @Test fun deferredReadAfterCancelledAndRepeatedChoosers() {
        val first = stage("B")
        // Back from the next chooser: staging has happened, but nobody reads this copy.
        val cancelled = stage("C")
        assertEquals("B", first.readText())
        val next = stage("C")
        val repeat = stage("C")
        val files = listOf(first, cancelled, next, repeat)
        assertEquals(4, files.map { it.canonicalPath }.distinct().size)
        files.forEach { assertEquals("HP-42.pdf", it.name) }
        assertEquals("B", first.readText())
        assertEquals("C", next.readText())
        assertEquals("C", repeat.readText())
    }

    @Test fun downloadedFileCanBeReplacedAfterSelection() {
        val source = cache.newFile("drawing.pdf").apply { writeText("B") }
        val copy = source.inputStream().use { selected ->
            assertTrue(source.delete())
            source.writeText("C")
            shareSnapshot(cache.root, source.name, selected)
        }
        assertEquals(source.name, copy.name)
        assertNotEquals(source, copy)
        assertEquals("B", copy.readText())
        assertEquals("C", source.readText())
    }

    @Test fun concurrentSessionsNeverReuseAPath() {
        val pool = Executors.newFixedThreadPool(4)
        try {
            val start = CyclicBarrier(4)
            val requests = (1..4).map { n ->
                pool.submit<File> { start.await(5, TimeUnit.SECONDS); stage(n.toString()) }
            }
            val files = requests.map { it.get() }
            assertEquals(files.size, files.map { it.canonicalPath }.distinct().size)
            files.forEachIndexed { i, file -> assertEquals((i + 1).toString(), file.readText()) }
        } finally { pool.shutdownNow() }
    }

    @Test fun onlyTheSanitizedLeafAppearsInsideTheSession() {
        val root = File(cache.root, "downloads").canonicalFile
        val names = mapOf(".." to "download", " . " to "download", " " to "download",
            "../a/b\\c.pdf" to ".._a_b_c.pdf", "/absolute.txt" to "_absolute.txt", "Board Δ #1.step" to "Board Δ #1.step")
        for ((name, leaf) in names) {
            val file = stage("data", name).canonicalFile
            assertEquals(root, file.parentFile?.parentFile)
            assertEquals(leaf, file.name)
        }
        val original = stage("first", "a/b.pdf")
        stage("second", "a_b.pdf")
        assertEquals("first", original.readText())
    }

    @Test fun cleanupExpiresOnlyOldSharesAndDropsPartialWrites() {
        val expired = requireNotNull(stage("old").parentFile)
        val root = requireNotNull(expired.parentFile)
        val recent = stage("recent")
        val download = File(root, "abc123").apply { mkdir() }
        val old = System.currentTimeMillis() - 2 * 86_400_000L
        assertTrue(download.setLastModified(old))
        assertTrue(expired.setLastModified(old))
        stage("new")
        assertFalse(expired.exists())
        assertTrue(download.exists())
        assertEquals("recent", recent.readText())

        val before = root.listFiles()!!.toSet()
        assertThrows(IOException::class.java) {
            shareSnapshot(cache.root, "broken", object : InputStream() {
                override fun read(): Int = throw IOException()
            })
        }
        assertEquals(before, root.listFiles()!!.toSet())
    }
}
