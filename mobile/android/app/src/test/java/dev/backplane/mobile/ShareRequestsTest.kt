package dev.backplane.mobile

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.asCoroutineDispatcher
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.ByteArrayInputStream
import java.io.File
import java.nio.file.Files
import java.util.concurrent.Executor

class ShareRequestsTest {
    @get:Rule val cache = TemporaryFolder()

    // Distinct main and IO dispatchers on one queue: drive Back, pause and second
    // taps between copying and delivering the result without races or sleeps.
    private val queue = ArrayDeque<Runnable>()
    private fun dispatcher() = Executor { queue.addLast(it) }.asCoroutineDispatcher()
    private fun finish() { while (queue.isNotEmpty()) queue.removeFirst().run() }
    private var foreground = true
    private var launches = true
    private var errors = 0
    private val sent = mutableListOf<File>()
    private val shares = ShareRequests(CoroutineScope(dispatcher()), { cache.root }, { foreground }, { errors++ },
        { file -> if (launches) sent.add(file); launches }, dispatcher())
    private fun sessions() = File(cache.root, "downloads").listFiles().orEmpty().toSet()
    private fun preview() = shares.send("part.raw") { "preview".byteInputStream() }

    @Test fun previewKeepsBothTargetsFromLoadingThroughFailureAndReload() {
        try {
            for (lang in listOf("en", "es", "ja")) {
                Tr.fixed = lang
                var downloads = 0
                var bytes: ByteArray? = null
                fun actions() = previewActions("log.csv", shares, { bytes }, { error("unexpected copy") }) { downloads++ }
                val loading = actions()
                val target = loading.indexOfFirst { it.tag == "preview.download" }
                val labels = listOf(Msg.android_download_button, Msg.common_copy, Msg.android_files_share)
                val revisions = listOf(null, "first", null, null, "", "second")
                for (revision in revisions) {
                    bytes = revision?.toByteArray()
                    val row = actions()
                    assertEquals(labels, row.map { it.label })
                    assertEquals(listOf("preview.download", "preview.copy", "preview.share"), row.map { it.tag })
                    assertEquals(revision != null, row.last().onClick != null)
                    row[target].onClick!!()
                    loading.last().onClick?.invoke() // A disabled callback must stay inert after arrival.
                    finish()
                    assertTrue(sent.isEmpty())
                }
                assertEquals(revisions.size, downloads)
            }
        } finally { Tr.fixed = null }
    }

    @Test fun previewCopyUsesOnlyCurrentBytes() {
        var bytes: ByteArray? = null
        var copied: ByteArray? = null
        fun copy() = previewActions("a.mp4", shares, { bytes }, { copied = it }) { error("download") }[1]
        assertNull(copy().onClick)
        bytes = byteArrayOf(1)
        val old = copy()
        bytes = byteArrayOf(2)
        old.onClick!!()
        assertNull(copied)
        copy().onClick!!()
        assertArrayEquals(bytes, copied)
    }

    @Test fun changingRevisionInTheSamePreviewRetiresTheOldShare() {
        var bytes = "first".toByteArray()
        fun share() = previewActions("log.csv", shares, { bytes }, { error("unexpected copy") }) { error("unexpected download") }.last().onClick!!()
        share()
        queue.removeFirst().run() // Copy complete, handoff queued.
        bytes = "second".toByteArray()
        finish()
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())
        share()
        finish()
        assertEquals("log.csv", sent.single().name)
        assertArrayEquals(bytes, sent.single().readBytes())
    }

    @Test fun dismissingARowStopsItsCopyButNotANewerShare() {
        var present = true
        val input = "row".byteInputStream()
        shares.send("part.raw", { present }) { input }
        present = false
        shares.cancelIfStale()
        finish()
        assertEquals(3, input.available())
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())

        present = true
        shares.send("part.raw", { present }) { "row".byteInputStream() }
        preview()
        present = false
        shares.cancelIfStale()
        finish()
        assertEquals("preview", sent.single().readText())
        assertEquals(0, errors)
    }

    @Test fun latestAcrossPreviewAndRowWinsEvenIfFirstCopyHasFinished() {
        preview()
        queue.removeFirst().run()
        val row = cache.newFile("part.raw").apply { writeText("row") }
        shares.send(row.name) { row.inputStream() }
        finish()
        assertEquals("row", sent.single().readText())
        assertEquals(setOf(sent.single().parentFile), sessions())

        var present = true
        shares.send(row.name, { present }) { row.inputStream() }
        present = false
        finish()
        assertEquals(1, sent.size)
        assertEquals(setOf(sent.single().parentFile), sessions())
    }

    @Test fun cancellingMidCopyStopsReadingAndDeletesPartialFile() {
        var reads = 0
        shares.send("part.zip") {
            object : ByteArrayInputStream(ByteArray(1024 * 1024)) {
                override fun read(b: ByteArray, off: Int, len: Int): Int {
                    reads++
                    shares.cancel()
                    return super.read(b, off, len)
                }
            }
        }
        finish()
        assertEquals(1, reads)
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())
        assertEquals(0, errors)
    }

    @Test fun identicalRetriesShareStorageButNeverReuseGrantedPaths() {
        preview()
        finish()
        val row = cache.newFile("part.raw").apply { writeText("preview") }
        shares.send(row.name) { row.inputStream() }
        finish()
        assertNotEquals(sent[0], sent[1])
        val links = runCatching { Files.createLink(File(cache.root, "probe").toPath(), row.toPath()) }.isSuccess
        if (links) assertTrue(Files.isSameFile(sent[0].toPath(), sent[1].toPath()))
        row.writeText("changed")
        shares.send(row.name) { row.inputStream() }
        finish()
        assertFalse(Files.isSameFile(sent[1].toPath(), sent[2].toPath()))
        assertEquals(listOf("preview", "preview", "changed"), sent.map { it.readText() })
        assertEquals(listOf("part.raw", "part.raw", "part.raw"), sent.map { it.name })
    }

    @Test fun losingPreviousCopyBeforeLinkFallsBackToTheFullStream() {
        val bytes = ByteArray(300_001) { it.toByte() }
        val first = shareSnapshot(cache.root, "part.raw", bytes.inputStream())
        val retry = object : ByteArrayInputStream(bytes) {
            override fun reset() {
                super.reset()
                assertTrue(first.delete()) // simulate cache eviction just after comparing
            }
        }
        val file = shareSnapshot(cache.root, first.name, retry, first)
        assertArrayEquals(bytes, file.readBytes())
    }
}
