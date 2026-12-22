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
import java.io.IOException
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

    @Test fun leavingPreviewBeforeRecompositionBlocksBothControls() {
        var path: String? = "part.raw"
        shares.enter { path == "part.raw" }
        val download = cache.newFile("part.raw").apply { writeText("row") }
        for (row in listOf(false, true)) {
            path = "part.raw"
            if (row) shares.send(download.name) { download.inputStream() } else preview()
            queue.removeFirst().run()
            assertEquals(1, sessions().size)
            path = null
            finish()
            assertTrue(sent.isEmpty())
            assertTrue(sessions().isEmpty())
        }
        assertEquals(0, errors)
    }

    @Test fun switchingAddProjectModeBlocksRowHandoffInEitherDirection() {
        shares.enter { true } // Same Add project page.
        for (start in listOf(false, true)) {
            var clone = start
            val leave = shares.enter { clone == start }
            shares.send("part.raw") { "row".byteInputStream() }
            queue.removeFirst().run()
            clone = !start
            finish() // Handoff before the old mode leaves composition.
            leave()
            assertTrue(sent.isEmpty())
            assertTrue(sessions().isEmpty())
        }
        assertEquals(0, errors)
    }

    @Test fun addProjectRoundTripBeforeRecompositionRetiresOnlyThePendingShare() {
        var clone = false
        shares.enter { !clone }
        fun select(next: Boolean) { shares.onOriginChange(clone, next); clone = next }

        shares.send("prior.csv") { "prior".byteInputStream() }
        select(false) // Reselect Open folder.
        finish()
        val prior = sent.single()

        shares.send("part.raw") { "row".byteInputStream() }
        queue.removeFirst().run() // Copy complete, handoff queued.
        select(true)
        select(false)
        finish() // No disposal, and the original predicate is true again.
        assertEquals(listOf(prior), sent)
        assertEquals(setOf(prior.parentFile), sessions())

        shares.send("part.raw") { "fresh".byteInputStream() }
        finish()
        assertEquals(listOf("prior", "fresh"), sent.map { it.readText() })
        assertEquals(0, errors)
    }

    @Test fun folderChangeCancelsOnlyTheOldRequestAcrossRecomposition() {
        var path: String? = null
        val leave = shares.enter { path == null }
        val row = cache.newFile("part.raw").apply { writeText("row") }
        shares.send(row.name) { row.inputStream() }
        queue.removeFirst().run()
        path = "/work/board"
        leave()
        shares.enter { path == "/work/board" }
        finish() // The new origin is valid, but the outgoing request must be gone.
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())

        shares.send(row.name) { row.inputStream() }
        finish()
        val granted = sent.single()

        shares.send(row.name) { row.inputStream() }
        queue.removeFirst().run()
        path = "/work" // .. before recomposition
        finish()
        assertEquals(listOf(granted), sent)
        assertEquals(setOf(granted.parentFile), sessions())
        assertEquals("row", granted.readText())
        assertEquals(0, errors)
    }

    @Test fun leavingCloneFolderPickerBeforeRecompositionBlocksRowHandoff() {
        shares.enter { true } // Still on Add project.
        var browsing = true
        shares.enter { browsing }
        shares.send("part.raw") { "row".byteInputStream() }
        queue.removeFirst().run()
        browsing = false
        finish()
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())
        assertEquals(0, errors)
    }

    @Test fun returningFromCloneProgressToTheFormRetiresTheOldRowShare() {
        val row = cache.newFile("part.raw").apply { writeText("row") }
        for (recomposed in listOf(false, true)) {
            var displayed: String? = "c1"
            val leave = shares.enter { displayed == "c1" }
            shares.send(row.name) { row.inputStream() }
            queue.removeFirst().run()
            displayed = null // Back on a cancelled job, or a refresh lost the running job.
            if (recomposed) leave()
            finish() // Before the next frame, or after the old origin has left.
            if (!recomposed) leave()
            assertTrue(sent.isEmpty())
            assertTrue(sessions().isEmpty())
        }
        shares.enter { true } // Fresh tap on the form.
        shares.send(row.name) { row.inputStream() }
        finish()
        assertEquals("row", sent.single().readText())
        assertEquals(0, errors)
    }

    @Test fun cloneRowShareTracksTheDisplayedJobAcrossProgressUpdatesAndRetry() {
        var job = CloneJob.of(org.json.JSONObject("""{"id":"c1","state":"running","pct":10}"""))!!
        val id = job.id
        shares.enter { job.id == id }
        shares.send("part.raw") { "row".byteInputStream() }
        queue.removeFirst().run()
        job = job.copy(pct = 50)
        finish()
        val granted = sent.single()

        job = job.copy(state = "cancelled")
        shares.send("part.raw") { "row".byteInputStream() }
        queue.removeFirst().run()
        job = job.copy(id = "c2", state = "running", pct = 0) // Try again before recomposition.
        finish()
        assertEquals(listOf(granted), sent)
        assertEquals(setOf(granted.parentFile), sessions())
        assertEquals("row", granted.readText())
        assertEquals(0, errors)
    }

    @Test fun switchingReviewPagesRetiresTheOldShareButAllowsAFreshTap() {
        var page = "Checks"
        for ((next, recomposed) in listOf("BOM" to false, "Comments" to true)) {
            val origin = page
            val leave = shares.enter { page == origin }
            shares.send("part.raw") { "row".byteInputStream() }
            queue.removeFirst().run()
            page = next
            if (recomposed) leave()
            finish() // Handoff before the next frame, or after the old page left composition.
            if (!recomposed) leave()
            assertTrue(sent.isEmpty())
            assertTrue(sessions().isEmpty())
        }
        shares.enter { page == "Comments" }
        shares.send("part.raw") { "row".byteInputStream() }
        finish()
        assertEquals("row", sent.single().readText())
        assertEquals(0, errors)
    }

    @Test fun reviewRoundTripBeforeRecompositionStopsTheQueuedCopy() {
        var page = "Checks"
        shares.enter { page == "Checks" }
        fun select(next: String) { shares.onOriginChange(page, next); page = next }

        val input = "row".byteInputStream()
        shares.send("part.raw") { input }
        select("BOM")
        select("Checks")
        finish()
        assertEquals(3, input.available())
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())

        shares.send("part.raw") { "fresh".byteInputStream() }
        select("Checks")
        finish()
        assertEquals("fresh", sent.single().readText())
        assertEquals(0, errors)
    }

    @Test fun addHubTracksTheSetupStepAndScannerBeforeRecomposition() {
        val choice = OnboardingLogic.initial(repair = false, adding = true, enterpriseSignedIn = false)
        var state = OnboardingLogic.reduce(choice, OnboardingLogic.Action.ChooseLocal)
        var scanning = false
        fun screen() = state.step to scanning
        fun navigate(change: () -> Unit) {
            val origin = screen()
            val leave = shares.enter { screen() == origin }
            shares.send("part.raw") { "row".byteInputStream() }
            queue.removeFirst().run()
            change()
            finish()
            leave()
            assertTrue(sent.isEmpty())
            assertTrue(sessions().isEmpty())
        }
        navigate { scanning = true }
        navigate { scanning = false }
        navigate { state = OnboardingLogic.reduce(state, OnboardingLogic.Action.Back) }

        state = OnboardingLogic.reduce(state, OnboardingLogic.Action.ChooseEnterprise)
        shares.enter { state.step == OnboardingLogic.Step.ENTERPRISE_SIGN_IN && !scanning }
        shares.send("part.raw") { "row".byteInputStream() }
        queue.removeFirst().run()
        state = OnboardingLogic.reduce(state, OnboardingLogic.Action.EnterpriseWaiting)
        finish() // A status update on the same step preserves the tap.
        assertEquals("row", sent.single().readText())
        assertEquals(0, errors)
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

    @Test fun rowSurvivesNavigationButItsRequestDoesNot() {
        val leave = shares.enter { true }
        val download = cache.newFile("part.zip").apply { writeText("pinned") }
        shares.send(download.name) { download.inputStream() }
        queue.removeFirst().run()
        leave()
        shares.enter { true }
        finish()
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())

        shares.send(download.name) { download.inputStream() }
        assertTrue(download.delete())
        download.writeText("new")
        finish()
        assertEquals("pinned", sent.single().readText())
    }

    @Test fun lossOfFocusAndPauseThenResumeDoNotLaunch() {
        preview()
        foreground = false
        finish()
        assertTrue(sessions().isEmpty())
        foreground = true
        preview()
        queue.removeFirst().run()
        shares.cancel() // onPause, then back in the foreground before dispatch
        finish()
        assertTrue(sent.isEmpty())
        assertTrue(sessions().isEmpty())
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

    @Test fun failedLaunchAndFailedOpenKeepOnlyEarlierGrant() {
        preview()
        finish()
        launches = false
        preview()
        finish()
        preview() // even a second tap that fails to open supersedes this one
        shares.send("missing") { throw IOException() }
        finish()
        assertEquals(2, errors)
        assertEquals(setOf(sent.single().parentFile), sessions())
        assertEquals("preview", sent.single().readText())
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
