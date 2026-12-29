package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class SnapshotCacheTest {

    private fun tempDir(): File = Files.createTempDirectory("bp-snap-test").toFile()

    @Test
    fun shellRoundTripPreservesSideTabsRouteAnchorsAndFullThreadFields() {
        val dir = tempDir()
        try {
            val cache = SnapshotCache(dir)
            val snap = ShellSnapshot(
                hub = "hub-a.ts.net:3787",
                epoch = "ep-101",
                seq = 4242L,
                savedAt = 1_700_000_000_000L,
                projects = listOf(
                    DProject(id = "p1", title = "Backplane", root = "/repo", threadCount = 5, updatedAt = 1000L, waiting = 1, key = "p1"),
                ),
                threads = listOf(
                    DThread(
                        id = "t1", project = "p1", title = "Active PCB Review", state = "idle", updatedAt = 2000L,
                        pinned = true, settled = false, archived = false, provider = "claude", model = "opus",
                        preview = "Checked DRC", waiting = 0, parent = "t0", status = "finished",
                        pinOrder = 2, history = false, forkOf = "t-orig", ctxPct = 64, chipResetAt = 1_800_000_000L,
                    ),
                ),
                features = setOf("shell", "open", "sections", "seqDelta"),
                sectionsJson = JSONArray().put(JSONObject().put("id", "needs").put("kind", "threads").put("title", "Needs you").put("count", 1).put("open", true)),
                groupsToJson = JSONArray().put(JSONObject().put("value", "g1").put("label", "Hardware")),
                sideTabsJson = JSONArray()
                    .put(JSONObject().put("id", "focus").put("title", "Focus").put("count", 2).put("open", true))
                    .put(JSONObject().put("id", "crew").put("title", "Crew").put("count", 1).put("open", true)),
                machinesJson = JSONArray()
                    .put(JSONObject().put("value", "").put("label", "All").put("on", true))
                    .put(JSONObject().put("value", "alex-cloud-hub-2").put("label", "cloud-hub-2").put("away", true)),
                homeJson = JSONObject().put("kind", "here").put("id", "m1").put("name", "desktop").put("online", true),
                bots = listOf(DataClient.Bot(id = "b1", name = "Bub", thread = "t-bub", uber = true)),
                rooms = listOf(DataClient.Room(id = "r1", name = "Design")),
                shellHashes = mapOf("p:p1" to "abc12345", "@sections" to "def67890"),
                activeRoute = ActiveRoute(kind = "thread", threadId = "t1", homeTab = "FOCUS"),
                scrollAnchors = mapOf("t1" to ScrollAnchor(entryId = "e25", offsetPx = 148, stick = false)),
            )

            assertTrue(cache.saveShell(snap))
            val loaded = cache.loadShell("hub-a.ts.net:3787")
            assertNotNull(loaded)
            loaded!!
            assertEquals("ep-101", loaded.epoch)
            assertEquals(4242L, loaded.seq)
            assertEquals(1, loaded.projects.size)
            assertEquals(1, loaded.threads.size)
            val t = loaded.threads.first()
            assertEquals("finished", t.status)
            assertEquals("t0", t.parent)
            assertEquals("t-orig", t.forkOf)
            assertEquals(64, t.ctxPct)
            assertEquals(1_800_000_000L, t.chipResetAt)
            assertEquals(2, t.pinOrder)
            assertEquals(2, DSideTab.list(loaded.sideTabsJson).size)
            // the machine switcher keeps its rows: a hub that says "unchanged" sends none
            assertEquals(listOf("All" to false, "cloud-hub-2" to true), parseChips(loaded.machinesJson).map { it.label to it.away })
            assertEquals("desktop", parseHome(loaded.homeJson)?.name)
            assertEquals("t-bub", loaded.bots.first().thread)
            assertEquals("thread", loaded.activeRoute.kind)
            assertEquals("t1", loaded.activeRoute.threadId)
            assertEquals(ScrollAnchor("e25", 148, false), loaded.scrollAnchors["t1"])
            assertEquals("abc12345", loaded.shellHashes["p:p1"])
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun threadRoundTripPreservesHashesOlderCursorAndClearsLiveFlagOnDisk() {
        val dir = tempDir()
        try {
            val cache = SnapshotCache(dir)
            val snap = ThreadSnapshot(
                hub = "hub-a.ts.net:3787",
                threadId = "t1",
                epoch = "ep-101",
                seq = 4250L,
                older = "cursor-40",
                ids = listOf("e1", "e2"),
                hashes = mapOf("@ids" to "h-ids", "@thread" to "h-th"),
                entries = listOf(
                    DEntry(id = "e1", kind = "user", text = "Hello", at = 100L, clientId = "cid-1", h = "hash-e1"),
                    DEntry(id = "e2", kind = "assistant", text = "Streaming...", at = 200L, live = true, h = "hash-e2"),
                ),
            )
            assertTrue(cache.saveThread(snap))
            val loaded = cache.loadThread("hub-a.ts.net:3787", "t1")
            assertNotNull(loaded)
            loaded!!
            assertEquals("ep-101", loaded.epoch)
            assertEquals(4250L, loaded.seq)
            assertEquals("cursor-40", loaded.older)
            assertEquals(listOf("e1", "e2"), loaded.ids)
            assertEquals("h-ids", loaded.hashes["@ids"])
            assertEquals(2, loaded.entries.size)
            assertEquals("hash-e1", loaded.entries[0].h)
            assertEquals("cid-1", loaded.entries[0].clientId)
            assertEquals("hash-e2", loaded.entries[1].h)
            assertFalse("live flag must be cleared on disk so offline launch has no phantom spinner", loaded.entries[1].live)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun crossHubIsolationPreventsLeaks() {
        val dir = tempDir()
        try {
            val cache = SnapshotCache(dir)
            assertTrue(cache.saveShell(ShellSnapshot(hub = "hub-a.ts.net:3787", epoch = "ep-a", seq = 10L)))
            assertTrue(cache.saveThread(ThreadSnapshot(hub = "hub-a.ts.net:3787", threadId = "t1", entries = listOf(DEntry("e1", "user", "secret-a", 1L)))))

            assertNull(cache.loadShell("hub-b.ts.net:3787"))
            assertNull(cache.loadThread("hub-b.ts.net:3787", "t1"))

            // Even if a file were somehow copied into hub-b's folder, internal hub field check rejects it.
            val hubAFile = File(dir, "snap-v2/hub-a.ts.net_3787/shell.json")
            val hubBFile = File(dir, "snap-v2/hub-b.ts.net_3787/shell.json")
            hubBFile.parentFile?.mkdirs()
            hubAFile.copyTo(hubBFile, overwrite = true)
            assertNull(cache.loadShell("hub-b.ts.net:3787"))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun pruneThreadsAlwaysRetainsActiveAndMailroomPinnedThreads() {
        val dir = tempDir()
        try {
            val cache = SnapshotCache(dir)
            val hub = "hub-a.ts.net:3787"
            for (i in 1..(SnapshotCache.MAX_CACHED_THREADS + 6)) {
                val tid = "t$i"
                assertTrue(cache.saveThread(ThreadSnapshot(hub = hub, threadId = tid, entries = listOf(DEntry("e$i", "user", "msg $i", i.toLong())))))
                // Give older threads earlier mtime so t1/t2 would be evicted if not pinned.
                File(dir, "snap-v2/hub-a.ts.net_3787/threads/$tid.json").setLastModified(1_000_000L + i * 1000L)
            }
            cache.pruneThreads(hub, pinnedIds = setOf("t1", "t2"))
            assertNotNull("active thread t1 must stay pinned", cache.loadThread(hub, "t1"))
            assertNotNull("mailroom/uberbot thread t2 must stay pinned", cache.loadThread(hub, "t2"))
            val remaining = File(dir, "snap-v2/hub-a.ts.net_3787/threads").listFiles()?.count { it.name.endsWith(".json") } ?: 0
            assertEquals(SnapshotCache.MAX_CACHED_THREADS, remaining)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun reconcileThreadEntriesPreservesOlderLoadedPagesOnReconnect() {
        val olderPage = (1..10).map { DEntry("e$it", "user", "old $it", it.toLong()) }
        val newerPage = (11..20).map { DEntry("e$it", "assistant", "new $it", it.toLong()) }
        val existing = olderPage + newerPage

        // Reconnect returns newest window e11..e21 (with e21 newly added while offline).
        val delta = listOf(DEntry("e21", "assistant", "arrived offline", 21L, h = "h21"))
        val serverIds = (11..21).map { "e$it" }
        val reconciled = SnapshotCache.reconcileThreadEntries(existing, delta, serverIds, unchanged = false)

        assertEquals(21, reconciled.size)
        assertEquals("e1", reconciled.first().id)
        assertEquals("e10", reconciled[9].id)
        assertEquals("e11", reconciled[10].id)
        assertEquals("e21", reconciled.last().id)
        assertEquals("arrived offline", reconciled.last().text)
    }

    @Test
    fun reconcileThreadEntriesStreamingFinalCommitNoDuplicateNoRegression() {
        val existing = listOf(
            DEntry("e1", "user", "explain DRC", 1L),
            DEntry("live-1", "assistant", "Partial streaming reply", 2L, live = true),
        )
        // Final commit replaces live-1 with final-1 in place.
        val finalCommit = DEntry("final-1", "assistant", "Complete finalized reply with details.", 3L, replaces = "live-1", live = false, h = "hf1")
        val afterFinal = SnapshotCache.reconcileThreadEntries(
            existing = existing,
            delta = listOf(finalCommit),
            serverIds = listOf("e1", "final-1"),
            unchanged = false,
        )
        assertEquals(listOf("e1", "final-1"), afterFinal.map { it.id })
        assertFalse(afterFinal[1].live)
        assertEquals("Complete finalized reply with details.", afterFinal[1].text)

        // A stale/late live partial for final-1 must never regress finalized text.
        val stalePartial = DEntry("final-1", "assistant", "Complete", 2L, live = true)
        val afterStale = SnapshotCache.reconcileThreadEntries(
            existing = afterFinal,
            delta = listOf(stalePartial),
            serverIds = listOf("e1", "final-1"),
            unchanged = false,
        )
        assertSame(afterFinal, afterStale)
        assertEquals("Complete finalized reply with details.", afterStale[1].text)
        assertFalse(afterStale[1].live)
    }

    @Test
    fun reconcileThreadEntriesDeduplicatesOutboxClientIds() {
        val existing = listOf(
            DEntry("e1", "user", "first", 1L),
            DEntry("local:c1", "user", "queued 1", 2L, clientId = "c1", sending = true),
            DEntry("local:c2", "user", "queued 2", 3L, clientId = "c2", sending = true),
        )
        val serverEcho = DEntry("e2", "user", "queued 1", 2L, clientId = "c1", h = "h2")
        val merged = SnapshotCache.reconcileThreadEntries(
            existing = existing,
            delta = listOf(serverEcho),
            serverIds = listOf("e1", "e2"),
            unchanged = false,
        )
        assertEquals(listOf("e1", "e2", "local:c2"), merged.map { it.id })
        assertFalse(merged[1].sending)
        assertTrue(merged[2].sending)
    }

    /** 25 s without an answer: "Not sent". Then the hub's entry comes after all: one row, however it comes and whether the hub still knows the clientId. */
    @Test
    fun aDeliveredMessageEndsItsNotSentRow() {
        val first = DEntry("e1", "user", "first", 1L)
        val held = listOf(first, DEntry("local:c1", "user", "photo", 2L, clientId = "c1", failed = true), DEntry("local:c2", "user", "other", 3L, clientId = "c2", failed = true))
        for (echo in listOf(DEntry("c1", "user", "photo", 2L, clientId = "c1"), DEntry("c1", "user", "photo", 2L))) {
            assertEquals(listOf("e1", "c1", "local:c2"), SnapshotCache.reconcilePushedEntry(held, echo).map { it.id })
            assertEquals(listOf("e1", "c1", "local:c2"), SnapshotCache.reconcilePushedEntry(listOf(first, echo) + held.drop(1), echo).map { it.id })
            assertEquals(listOf("e1", "c1", "local:c2"), SnapshotCache.reconcileThreadEntries(held, listOf(echo), listOf("e1", "c1"), false).map { it.id })
            assertEquals(listOf("local:c2"), SnapshotCache.unsent(held, listOf(first, echo)).map { it.id })
        }
    }

    @Test
    fun reconcilePushedEntryHandlesLiveToFinalAndReplacesAndDedup() {
        val start = listOf(
            DEntry("e1", "user", "hi", 1L),
            DEntry("live-9", "assistant", "Drafting...", 2L, live = true),
        )
        val finalized = DEntry("m9", "assistant", "Drafting complete.", 3L, replaces = "live-9", live = false)
        val after = SnapshotCache.reconcilePushedEntry(start, finalized)
        assertEquals(listOf("e1", "m9"), after.map { it.id })
        assertFalse(after[1].live)

        // Late live partial with same id must not overwrite finalized entry.
        val latePartial = DEntry("m9", "assistant", "Drafting", 2L, live = true)
        assertSame(after, SnapshotCache.reconcilePushedEntry(after, latePartial))
    }

    @Test
    fun epochChangeDetection() {
        assertTrue(SnapshotCache.isEpochChanged("ep-1", "ep-2"))
        assertFalse(SnapshotCache.isEpochChanged("ep-1", "ep-1"))
        assertFalse(SnapshotCache.isEpochChanged("", "ep-2"))
        assertFalse(SnapshotCache.isEpochChanged("ep-1", ""))
    }

    @Test
    fun interruptedCatchUpNeverPairsShellSeqWithStaleThreadSnapshot() {
        val dir = tempDir()
        try {
            val cache = SnapshotCache(dir)
            val hub = "hub-a.ts.net:3787"
            // Initial synced state at seq 420 for both shell and thread t1.
            assertTrue(cache.saveShell(ShellSnapshot(hub = hub, epoch = "ep-1", seq = 420L, activeRoute = ActiveRoute("thread", "t1"))))
            assertTrue(cache.saveThread(ThreadSnapshot(hub = hub, threadId = "t1", epoch = "ep-1", seq = 420L, entries = listOf(DEntry("e1", "user", "hi", 1L)))))

            // Reconnect: shell.sync completes at seq 500, then socket drops BEFORE thread.open replies.
            // Shell snapshot advances to seq 500; thread snapshot MUST remain at seq 420.
            assertTrue(cache.saveShell(ShellSnapshot(hub = hub, epoch = "ep-1", seq = 500L, activeRoute = ActiveRoute("thread", "t1"))))

            val reloadedShell = cache.loadShell(hub)!!
            val reloadedThread = cache.loadThread(hub, "t1")!!
            assertEquals(500L, reloadedShell.seq)
            assertEquals("thread cursor must stay at 420 so next cold relaunch fetches 420..500 delta", 420L, reloadedThread.seq)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun unknownThreadErrorClassifierIgnoresTransientAndAuthRefusals() {
        assertTrue(SnapshotCache.isUnknownThreadError("unknown thread"))
        assertTrue(SnapshotCache.isUnknownThreadError("notFound"))
        assertTrue(SnapshotCache.isUnknownThreadError("Thread deleted"))
        assertFalse(SnapshotCache.isUnknownThreadError("rate limited"))
        assertFalse(SnapshotCache.isUnknownThreadError("unauthorized"))
        assertFalse(SnapshotCache.isUnknownThreadError(""))
        assertFalse(SnapshotCache.isUnknownThreadError(null))
    }

    @Test
    fun concurrentAtomicWritesNeverCorruptOrLeaveTempFiles() {
        val dir = tempDir()
        try {
            val cache = SnapshotCache(dir)
            val hub = "hub-a.ts.net:3787"
            val threads = (1..8).map { idx ->
                Thread {
                    for (round in 1..15) {
                        assertTrue(cache.saveShell(ShellSnapshot(hub = hub, epoch = "ep-1", seq = (idx * 100 + round).toLong())))
                    }
                }
            }
            threads.forEach { it.start() }
            threads.forEach { it.join() }
            val loaded = cache.loadShell(hub)
            assertNotNull(loaded)
            val leftovers = File(dir, "snap-v2/hub-a.ts.net_3787").listFiles()?.filter { it.name.endsWith(".tmp") } ?: emptyList()
            assertTrue("no .tmp leftovers allowed: $leftovers", leftovers.isEmpty())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun crewReconnectRepairUpdatesFinishedBotAndSkipsUnchangedNoOp() {
        fun row(id: String, project: String, title: String, state: String, updatedAt: Long) = DThread(
            id = id, project = project, title = title, state = state, updatedAt = updatedAt,
            pinned = false, settled = false, archived = false, provider = "claude", model = "", preview = "", waiting = 0,
        )
        val staleA = row("ta", "", "Bot A", "working", 2000L)
        val staleB = row("tb", "", "Bot B", "working", 1900L)
        val proj = row("t-proj", "p1", "Proj", "idle", 1800L)
        val cached = listOf(staleA, staleB, proj)
        assertEquals(BotStatusLine("working", "run"), botStatusLine("", "ta", staleA.state, 0, "", emptySet(), false))

        val freshA = staleA.copy(state = "idle", updatedAt = 2100L)
        val (afterA, changedA) = SnapshotCache.mergePushedThread(cached, freshA)
        assertTrue(changedA)
        val rowA = afterA.first { it.id == "ta" }
        val rowB = afterA.first { it.id == "tb" }
        assertEquals(BotStatusLine("bot", "dim"), botStatusLine("", "ta", rowA.state, rowA.waiting, rowA.status, emptySet(), false))
        assertEquals(BotStatusLine("working", "run"), botStatusLine("", "tb", rowB.state, rowB.waiting, rowB.status, emptySet(), false))

        val (afterNoOp, changedNoOp) = SnapshotCache.mergePushedThread(afterA, freshA)
        assertFalse(changedNoOp)
        assertSame(afterA, afterNoOp)

        val unsorted = listOf(proj, freshA, staleB)
        val (afterUnsorted, changedUnsorted) = SnapshotCache.mergePushedThread(unsorted, freshA)
        assertFalse(changedUnsorted)
        assertSame(unsorted, afterUnsorted)
    }

    // Read to its beginning, then kept as its newest entries: the way back up must start where the kept entries do.
    @Test
    fun aTrimmedThreadGoesOnFromItsOwnStartNotTheUntrimmedOnes() {
        val dir = File.createTempFile("snap", "").let { it.delete(); it.mkdirs(); it }
        try {
            val cache = SnapshotCache(dir)
            fun es(text: String) = (1..320).map { DEntry("e$it", "user", text, it.toLong()) }
            val starts = (1..320 step 32).associate { "e$it" to if (it == 1) null else "$it" }
            cache.saveThread(ThreadSnapshot("h", "t", entries = es("x"), older = null, starts = starts))
            cache.loadThread("h", "t")!!.let { assertEquals("e257", it.entries.first().id); assertEquals("257", it.older); assertTrue(it.exact) }
            // over the byte budget it is cut again, at a page start again
            cache.saveThread(ThreadSnapshot("h", "t", entries = es("x".repeat(5000)), older = null, starts = starts))
            cache.loadThread("h", "t")!!.let { assertEquals("e289", it.entries.first().id); assertEquals("289", it.older); assertTrue(it.exact) }
            // no page start among them: unknown, not the beginning
            cache.saveThread(ThreadSnapshot("h", "t", entries = es("x"), older = null))
            cache.loadThread("h", "t")!!.let { assertEquals(80, it.entries.size); assertEquals(null, it.older); assertFalse(it.exact) }
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun openingAgainKeepsTheReadersCursorWhilePagesAboveAreKept() {
        fun es(r: IntRange) = r.map { DEntry("e$it", "user", "x", it.toLong()) }
        val page = (65..96).map { "e$it" }
        assertEquals("33", SnapshotCache.olderAfterOpen(es(33..96), page, mine = "33", page = "65"))
        assertEquals("the beginning stays the beginning", null, SnapshotCache.olderAfterOpen(es(1..96), page, mine = null, page = "65"))
        assertEquals("65", SnapshotCache.olderAfterOpen(es(65..96), page, mine = "33", page = "65"))
        assertEquals("65", SnapshotCache.olderAfterOpen(emptyList(), page, mine = null, page = "65"))
    }

    // The hub's newest page can be all activity that is not shown: ids [], and a cursor. The pages read above it stay while it is the same page.
    @Test
    fun aNewestPageThatShowsNothingKeepsWhatWasReadAboveItOnlyWhileItIsTheSamePage() {
        assertTrue(SnapshotCache.sameEmptyPage(emptyList(), page = "200", last = "200"))
        assertFalse("rows were added: there may be entries between", SnapshotCache.sameEmptyPage(emptyList(), page = "260", last = "200"))
        assertFalse("not known, as after a restart", SnapshotCache.sameEmptyPage(emptyList(), page = "200", last = null))
        assertFalse("the whole thread shows nothing", SnapshotCache.sameEmptyPage(emptyList(), page = null, last = null))
        assertFalse(SnapshotCache.sameEmptyPage(listOf("e200"), page = "200", last = "200"))
        // and when it is not: the page's own cursor, never the one above the entries let go
        val held = (100..150).map { DEntry("e$it", "user", "x", it.toLong()) }
        val merged = SnapshotCache.reconcileThreadEntries(held, emptyList(), emptyList(), unchanged = false)
        assertEquals("260", SnapshotCache.olderAfterOpen(merged, emptyList(), mine = "100", page = "260"))
    }
}
