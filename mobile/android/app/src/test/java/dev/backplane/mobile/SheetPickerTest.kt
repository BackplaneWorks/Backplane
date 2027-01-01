package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SheetPickerTest {
    @Test
    fun parseSheetsAssignsDistinctInstanceIdsForRepeatedSheetFiles() {
        val rows = parseSheetRows(
            listOf(
                "0\t0\tRoot\t/boards/qpp/quad_power_profiler.kicad_sch",
                "1\t0\tChannel 1\t/boards/qpp/channel.kicad_sch",
                "1\t0\tChannel 2\t/boards/qpp/channel.kicad_sch",
                "1\t0\tChannel 3\t/boards/qpp/channel.kicad_sch",
                "1\t0\tChannel 4\t/boards/qpp/channel.kicad_sch",
            ).joinToString("\n"),
            boxes = "/boards/qpp/quad_power_profiler.kicad_sch\t10 20 50 40\t60 20 100 40\t10 50 50 70\t60 50 100 70",
        )
        assertEquals(5, rows.size)
        assertEquals(5, rows.map { it.id }.toSet().size)
        assertNotEquals(rows[1].id, rows[2].id)
        assertEquals("10 20 50 40", rows[1].box)
        assertEquals("60 20 100 40", rows[2].box)
        assertEquals("Channel 3", activeSheet(rows, "/boards/qpp/channel.kicad_sch", rows[3].id).name)
        assertEquals("Channel 3", activeSheet(rows, "/boards/qpp/channel.kicad_sch", "", nameHint = "Channel 3").name)
        assertEquals("Channel 1", activeSheet(rows, "/boards/qpp/channel.kicad_sch", "").name)
        assertEquals("Root", activeSheet(rows, "", "").name)
    }

    @Test
    fun sheetHierarchyScopesPerProjectRootAndIsolatesIndependentHubGenerations() {
        val localRows = listOf(
            "0\t0\tmain.kicad_sch\t/local/a/main.kicad_sch",
            "1\t0\t50V Boost\t/local/a/boost1.kicad_sch",
            "1\t0\t75V Boost\t/local/a/boost2.kicad_sch",
        ).joinToString("\n")
        val farRows = listOf(
            "0\t0\tremote.kicad_sch\t/far/b/remote.kicad_sch",
            "1\t0\tPower\t/far/b/power.kicad_sch",
        ).joinToString("\n")

        var state = SheetHierarchyState()
        state = state.onWatchStarted("/local/a", 1_000L).receive(slot = "", projectRoot = "/local/a", genStr = "100", rowsText = localRows, nowMs = 1_050L)
        assertEquals(3, state.sheetsFor("/local/a", "/local/a/main.kicad_sch").size)
        // Different project or different board top sheet must not receive stale rows.
        assertTrue(state.sheetsFor("/far/b", "/far/b/remote.kicad_sch").isEmpty())
        assertTrue(state.sheetsFor("/local/a", "/local/a/other.kicad_sch").isEmpty())

        // Linked/far hub with independent gen=5 is accepted despite local hub having gen=100.
        state = state.onWatchStarted("/far/b", 1_100L).receive(slot = "", projectRoot = "/far/b", genStr = "5", rowsText = farRows, nowMs = 1_150L)
        assertEquals(2, state.sheetsFor("/far/b", "/far/b/remote.kicad_sch").size)
        assertEquals(3, state.sheetsFor("/local/a", "/local/a/main.kicad_sch").size)

        // Non-empty slot (e.g. compare/history) is always ignored.
        val afterSlot = state.receive(slot = "git\tdeadbeef", projectRoot = "/local/a", genStr = "101", rowsText = "0\t0\tOld\t/local/a/old.kicad_sch", nowMs = 1_200L)
        assertEquals(3, afterSlot.sheetsFor("/local/a", "/local/a/main.kicad_sch").size)

        // Overlapping watches on the SAME root reject an out-of-order lower gen (gen 6 arrives before gen 5).
        val raced = state
            .onWatchStarted("/far/b", 2_000L)
            .onWatchStarted("/far/b", 2_050L)
            .receive(slot = "", projectRoot = "/far/b", genStr = "6", rowsText = listOf(
                "0\t0\tremote.kicad_sch\t/far/b/remote.kicad_sch",
                "1\t0\tNewer\t/far/b/newer.kicad_sch",
            ).joinToString("\n"), nowMs = 2_100L)
            .receive(slot = "", projectRoot = "/far/b", genStr = "5", rowsText = listOf(
                "0\t0\tremote.kicad_sch\t/far/b/remote.kicad_sch",
                "1\t0\tOlder\t/far/b/older.kicad_sch",
            ).joinToString("\n"), nowMs = 2_150L)
        assertEquals("Newer", raced.sheetsFor("/far/b", "/far/b/remote.kicad_sch")[1].name)

        // Cross-root isolation: an outstanding watch on root B must NOT keep root A's burst active or reject A's restarted gen=1.
        val crossRoot = state
            .onWatchStarted("/local/a", 2_200L)
            .onWatchStarted("/far/b", 2_220L)
            .receive(slot = "", projectRoot = "/local/a", genStr = "6", rowsText = localRows, nowMs = 2_240L)
            .receive(slot = "", projectRoot = "/local/a", genStr = "1", rowsText = listOf(
                "0\t0\tmain.kicad_sch\t/local/a/main.kicad_sch",
                "1\t0\tRestartedA\t/local/a/boost_restarted.kicad_sch",
            ).joinToString("\n"), nowMs = 2_260L)
        assertEquals("RestartedA", crossRoot.sheetsFor("/local/a", "/local/a/main.kicad_sch")[1].name)

        // Silent remote hub restart (gen 6 -> 1) even 200ms later with no stopWatch/fleet/reconnect is accepted immediately.
        val afterImmediateSilentRestart = raced.receive(slot = "", projectRoot = "/far/b", genStr = "1", rowsText = listOf(
            "0\t0\tremote.kicad_sch\t/far/b/remote.kicad_sch",
            "1\t0\tRestarted\t/far/b/restarted.kicad_sch",
        ).joinToString("\n"), nowMs = 2_350L)
        assertEquals("Restarted", afterImmediateSilentRestart.sheetsFor("/far/b", "/far/b/remote.kicad_sch")[1].name)

        // Resetting generation floors (on stopWatch or fleet peer reconnect) clears any overlapping burst immediately.
        val afterReset = state.onWatchStarted("/far/b", 3_000L).onWatchStarted("/far/b", 3_050L).resetGenerations()
            .receive(slot = "", projectRoot = "/far/b", genStr = "1", rowsText = listOf(
                "0\t0\tremote.kicad_sch\t/far/b/remote.kicad_sch",
                "1\t0\tPower2\t/far/b/power2.kicad_sch",
            ).joinToString("\n"), nowMs = 3_100L)
        assertEquals("Power2", afterReset.sheetsFor("/far/b", "/far/b/remote.kicad_sch")[1].name)

        // Fresh state on full reconnect accepts gen=1.
        val reconnected = SheetHierarchyState().receive(slot = "", projectRoot = "/local/a", genStr = "1", rowsText = localRows)
        assertEquals(3, reconnected.sheetsFor("/local/a", "/local/a/main.kicad_sch").size)
    }

    @Test
    fun resolveActiveSheetsRejectsUnrelatedBoardTreeForFilesTargetAndKeepsStandaloneRoot() {
        val boardARows = listOf(
            "0\t0\ta.kicad_sch\t/proj/a/a.kicad_sch",
            "1\t0\tA Sub\t/proj/a/sub.kicad_sch",
        ).joinToString("\n")
        val boardBRows = listOf(
            "0\t0\tb.kicad_sch\t/proj/b/b.kicad_sch",
            "1\t0\tB Sub\t/proj/b/sub.kicad_sch",
        ).joinToString("\n")

        var state = SheetHierarchyState().receive("", "/proj", "1", boardARows)
        // Opening Board B's file from Files while Board A's tree is still cached must NOT attach Board A's tree.
        assertTrue(resolveActiveSheets(state, "/proj", topSch = "/proj/a/a.kicad_sch", targetSch = "b/sub.kicad_sch").isEmpty())

        // Once Board B's tree arrives from host inference, it matches b/sub.kicad_sch.
        state = state.receive("", "/proj", "2", boardBRows)
        val matched = resolveActiveSheets(state, "/proj", topSch = "/proj/a/a.kicad_sch", targetSch = "b/sub.kicad_sch")
        assertEquals(2, matched.size)
        assertEquals("/proj/b/b.kicad_sch", matched.first().file)

        // Navigating inside a standalone schematic (files.sch empty) uses standaloneRoot to retain its hierarchy.
        val standalone = resolveActiveSheets(state, "/proj", topSch = "", targetSch = "", standaloneRoot = "/proj/b/b.kicad_sch")
        assertEquals(2, standalone.size)
        assertEquals("B Sub", standalone[1].name)

        // Standalone schematic opened alongside an existing board (no matching hierarchy yet) preserves its own root for child & Up navigation.
        assertEquals(
            "/proj/extra/bench.kicad_sch",
            resolveNextStandaloneRoot(
                currentStandaloneRoot = "",
                rawTargetSch = "extra/bench.kicad_sch",
                topSch = "/proj/a/a.kicad_sch",
                activeSheets = emptyList(),
                root = "/proj",
            ),
        )
        // Opening a sub-sheet of the active board keeps standaloneRoot empty so Up returns to the board's top sheet.
        assertEquals(
            "",
            resolveNextStandaloneRoot(
                currentStandaloneRoot = "",
                rawTargetSch = "b/sub.kicad_sch",
                topSch = "/proj/b/b.kicad_sch",
                activeSheets = matched,
                root = "/proj",
            ),
        )
    }

    @Test
    fun parseSheetRowsNormalizesParentRelativePathsWhilePreservingBoxesAndRefs() {
        val rows = parseSheetRows(
            rows = listOf(
                "0\t0\tmain.kicad_sch\t/proj/boards/main.kicad_sch",
                "1\t0\tShared Power\t/proj/boards/../shared/power.kicad_sch",
                "2\t0\tRegulator\t/proj/boards/../shared/reg.kicad_sch",
            ).joinToString("\n"),
            boxes = listOf(
                "/proj/boards/main.kicad_sch\t10 10 50 40",
                "/proj/boards/../shared/power.kicad_sch\t5 5 25 20",
            ).joinToString("\n"),
            refs = "/proj/boards/../shared/power.kicad_sch\tU1\tR1",
        )
        assertEquals("/proj/shared/power.kicad_sch", rows[1].file)
        assertEquals("/proj/shared/reg.kicad_sch", rows[2].file)
        assertEquals("10 10 50 40", rows[1].box)
        assertEquals("5 5 25 20", rows[2].box)
        assertEquals(setOf("U1", "R1"), rows[1].refs)
        // Box hit-testing works on both parent and child using normalized paths (no `..` rejected by host viewer.watch).
        val hits = sheetHitsFor(rows, "/proj/shared/power.kicad_sch", rows[1].id)
        assertEquals(1, hits.size)
        assertEquals(rows[2].id, pickSheetHit(hits, 15_000f, 12_000f))
    }

    @Test
    fun tapOnSubSheetBoxPicksTargetSheetAndPrefersSmallestNestedBox() {
        val rows = parseSheetRows(
            rows = listOf(
                "0\t0\tmain.kicad_sch\t/proj/main.kicad_sch",
                "1\t0\t50V Boost\t/proj/boost1.kicad_sch",
                "2\t0\tController\t/proj/ctrl.kicad_sch",
                "2\t1\tLoopBack\t/proj/main.kicad_sch",
                "1\t0\t75V Boost\t/proj/boost2.kicad_sch",
            ).joinToString("\n"),
            boxes = listOf(
                "/proj/main.kicad_sch\t20 30 60 70\t70 30 110 70",
                "/proj/boost1.kicad_sch\t15 15 45 35\t50 15 80 35",
            ).joinToString("\n"),
        )

        // On root sheet (empty currentFile resolves to root): direct children are 50V Boost and 75V Boost.
        val rootHits = sheetHitsFor(rows, currentFile = "")
        assertEquals(2, rootHits.size)
        assertEquals(rows[1].id, pickSheetHit(rootHits, 40_000f, 50_000f))
        assertEquals(rows[4].id, pickSheetHit(rootHits, 90_000f, 50_000f))
        assertNull(pickSheetHit(rootHits, 5_000f, 5_000f))

        // Inside 50V Boost: only non-cycle direct child (Controller) is hit-testable; cycle LoopBack is excluded.
        val boostHits = sheetHitsFor(rows, currentFile = "/proj/boost1.kicad_sch", instanceId = rows[1].id)
        assertEquals(1, boostHits.size)
        assertEquals(rows[2].id, pickSheetHit(boostHits, 30_000f, 25_000f))
        assertNull(pickSheetHit(boostHits, 65_000f, 25_000f))

        // Parent navigation walks up the hierarchy.
        assertNull(parentSheet(rows, rows[0]))
        assertEquals(rows[0].id, parentSheet(rows, rows[1])?.id)
        assertEquals(rows[1].id, parentSheet(rows, rows[2])?.id)

        // Smallest containing box wins when boxes overlap.
        val nested = listOf(
            SheetHit("outer|1", floatArrayOf(0f, 0f, 100_000f, 100_000f)),
            SheetHit("inner|2", floatArrayOf(20_000f, 20_000f, 40_000f, 40_000f)),
        )
        assertEquals("inner|2", pickSheetHit(nested, 30_000f, 30_000f))
        assertEquals("outer|1", pickSheetHit(nested, 5_000f, 5_000f))
    }

    @Test
    fun probeSheetTargetResolvesHierarchyWindowsAndParentRelativePathsSafely() {
        val rows = parseSheetRows(
            listOf(
                "0\t0\tmain.kicad_sch\t/proj/main.kicad_sch",
                "1\t0\t50V Boost\t/proj/boost1.kicad_sch",
                "1\t0\t75V Boost\t/proj/boost2.kicad_sch",
                "2\t1\tLoop\t/proj/main.kicad_sch",
            ).joinToString("\n"),
        )
        val info = "sheet;name=50V Boost;file=boost1.kicad_sch"

        // Resolves against live hierarchy to the exact instance id.
        val target = Probe.sheetTarget(info, rows, currentFile = "/proj/main.kicad_sch", root = "/proj")
        assertEquals(rows[1].id to "50V Boost", target)

        // Relative currentFile from Files tab normalizes against root to an absolute watch path (matching Split/host keys).
        val fromRel = Probe.sheetTarget("sheet;name=Sub;file=child.kicad_sch", emptyList(), currentFile = "sub/main.kicad_sch", root = "/proj")
        assertEquals("/proj/sub/child.kicad_sch" to "Sub", fromRel)

        // Legitimate in-project parent-relative reference resolves cleanly; escaping root is rejected.
        val sibling = Probe.sheetTarget("sheet;name=Shared;file=../shared/power.kicad_sch", emptyList(), currentFile = "/proj/boards/main.kicad_sch", root = "/proj")
        assertEquals("/proj/shared/power.kicad_sch" to "Shared", sibling)
        assertNull(Probe.sheetTarget("sheet;name=Escape;file=../../secret.kicad_sch", emptyList(), currentFile = "/proj/boards/main.kicad_sch", root = "/proj"))

        // Windows drive-qualified absolute and relative paths resolve cleanly inside Windows project root.
        val winAbs = Probe.sheetTarget("sheet;name=WinChild;file=C:\\proj\\sub\\child.kicad_sch", emptyList(), currentFile = "C:\\proj\\main.kicad_sch", root = "C:\\proj")
        assertEquals("C:/proj/sub/child.kicad_sch" to "WinChild", winAbs)
        val winRel = Probe.sheetTarget("sheet;name=WinSibling;file=..\\shared\\pwr.kicad_sch", emptyList(), currentFile = "C:\\proj\\boards\\main.kicad_sch", root = "C:\\proj")
        assertEquals("C:/proj/shared/pwr.kicad_sch" to "WinSibling", winRel)
        assertNull(Probe.sheetTarget("sheet;name=WinEscape;file=..\\..\\Windows\\x.kicad_sch", emptyList(), currentFile = "C:\\proj\\boards\\main.kicad_sch", root = "C:\\proj"))

        // Never selects a cycle row or unrelated same-basename file in another directory.
        val multiDir = parseSheetRows(
            listOf(
                "0\t0\troot.kicad_sch\t/proj/root.kicad_sch",
                "1\t0\tA\t/proj/a/sub.kicad_sch",
                "1\t0\tB\t/proj/b/main.kicad_sch",
                "2\t1\tCycle\t/proj/root.kicad_sch",
            ).joinToString("\n"),
        )
        val crossDir = Probe.sheetTarget("sheet;name=Sub;file=sub.kicad_sch", multiDir, currentFile = "/proj/b/main.kicad_sch", root = "/proj")
        assertEquals("/proj/b/sub.kicad_sch" to "Sub", crossDir)

        // Non-sheet probe strings return null.
        assertNull(Probe.sheetTarget("symbol;ref=R1;value=5k1", rows, currentFile = "/proj/main.kicad_sch", root = "/proj"))
    }

    @Test
    fun splitPagesIncludeSheetPath() {
        assertEquals(
            listOf("1|proj|/proj/boost1.kicad_sch", "0|proj|"),
            PlotStore.pages("split", "proj", "/proj/boost1.kicad_sch", ""),
        )
    }

    @Test
    fun aRowsIdOpensItsFileWhenTheRowIsGone() {
        val id = DataClient.Sheet(1, false, "Amp", "/p/a|b/amp.kicad_sch", 3).id
        assertEquals("/p/a|b/amp.kicad_sch", sheetFileOf(id))
        assertEquals("/p/amp.kicad_sch", sheetFileOf("/p/amp.kicad_sch"))
        assertEquals("sub/amp|2.kicad_sch", sheetFileOf("sub/amp|2.kicad_sch"))
    }
}
