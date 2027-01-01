package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class PlotUploadTest {
    @Test fun plotFloatsKeepPaintOrderAndHandOffTheSameStorage() {
        val pieces = listOf(floatArrayOf(-0f, 1f), floatArrayOf(), FloatArray(4097) { it.toFloat() })
        val packed = PlotFloats(pieces.sumOf { it.size })
        val old = Floats()
        for (i in listOf(2, 1, 0)) {
            packed.addAll(pieces[i])
            old.addAll(pieces[i])
            assertEquals(old.size, packed.size)
        }
        assertTrue(old.array().contentEquals(packed.array()))
        assertSame(packed.array(), packed.array())
        assertEquals(0, PlotFloats(0).array().size)
    }

    @Test fun emptyAllocatesZeroAndUploadsNothing() {
        var allocBytes = -1
        var calls = 0
        uploadFloatChunks(0, 1024, { allocBytes = it }) { _, _, _ -> calls++ }
        assertEquals(0, allocBytes)
        assertEquals(0, calls)
    }

    @Test fun largeMeshStreamsInBoundedChunksWithoutGaps() {
        val total = 17_476_806 // ~69.9 MB packed QPP mesh
        var allocBytes = -1
        val ranges = mutableListOf<Triple<Int, Int, Int>>()
        uploadFloatChunks(total, UPLOAD_CHUNK_FLOATS, { allocBytes = it }) { offBytes, start, count ->
            ranges.add(Triple(offBytes, start, count))
        }
        assertEquals(total * 4, allocBytes)
        assertEquals(17, ranges.size)
        var cursor = 0
        for ((offBytes, start, count) in ranges) {
            assertEquals(cursor * 4, offBytes)
            assertEquals(cursor, start)
            assertTrue(count in 1..UPLOAD_CHUNK_FLOATS)
            cursor += count
        }
        assertEquals(total, cursor)
    }

    @Test fun exactBoundaryUsesSingleChunk() {
        val ranges = mutableListOf<Triple<Int, Int, Int>>()
        uploadFloatChunks(UPLOAD_CHUNK_FLOATS, UPLOAD_CHUNK_FLOATS, {}) { o, s, c -> ranges.add(Triple(o, s, c)) }
        assertEquals(listOf(Triple(0, 0, UPLOAD_CHUNK_FLOATS)), ranges)
    }

    private fun testChunk(infoId: Int): PlotChunk = PlotChunk(layer = 0, color = 0xff0000, alpha = 1f).apply {
        pieces.add(PlotChunk.Piece(info = infoId, caps = 0..0, tris = 0..0, box = floatArrayOf(0f, 0f, 10f, 10f)))
    }

    @Test fun glRestoreReplaysFrameSlabMeshPartsAndPickedHighlight() {
        val st = GlRestoreState()
        val ch = testChunk(42)
        val frame = PlotFrame("0|r|b", floatArrayOf(0f, 0f, 100f, 50f), floatArrayOf(1f, 2f, 99f, 48f), 1600f, listOf(ch), setOf(0), "", 1L)
        val mesh = PlotMesh(FloatArray(18), intArrayOf(1, 1, 1), floatArrayOf(0f, 0f, 0f, 1f, 1f, 1f))
        val part = PartGroup(mesh)
        st.setFrame(frame, 0x1f6f43)
        st.setMesh(mesh)
        st.setParts(listOf(part))
        st.setPicked("0,42")

        val log = mutableListOf<String>()
        st.snapshot().replay(
            load = { chunks, fresh, _ -> log.add("load:${chunks.size}:fresh=${fresh.size}") },
            slab = { edge, color -> log.add("slab:${edge.toList()}:$color") },
            mesh = { log.add("mesh:${it.colors.size}") },
            partsReset = { log.add("partsReset") },
            partAdd = { log.add("partAdd:${it.count}") },
            highlightAll = { log.add("highlightAll:${it.size}") },
            highlight = { c, p -> log.add("highlight:${c?.layer}:${p?.info}") },
        )
        assertEquals(
            listOf(
                "load:1:fresh=0",
                "slab:[1.0, 2.0, 99.0, 48.0]:${0x1f6f43}",
                "mesh:3",
                "partsReset",
                "partAdd:3",
                "highlight:0:42",
            ),
            log,
        )
    }

    @Test fun glRestorePrefersCrossProbeLitOverPickedAndClearResetsAll() {
        val st = GlRestoreState()
        val ch = testChunk(7)
        val frame = PlotFrame("0|r|b", floatArrayOf(0f, 0f, 10f, 10f), FloatArray(0), 1600f, listOf(ch), emptySet(), "", 1L)
        st.setFrame(frame, 0x123456)
        st.setPicked("0,7")
        st.setLit(listOf("0,7"))

        val log = mutableListOf<String>()
        st.snapshot().replay(
            load = { _, _, _ -> log.add("load") },
            slab = { edge, _ -> log.add("slab:${edge.toList()}") },
            mesh = { log.add("mesh") },
            partsReset = { log.add("partsReset") },
            partAdd = { log.add("partAdd") },
            highlightAll = { ps -> log.add("highlightAll:${ps.map { it.second.info }}") },
            highlight = { _, _ -> log.add("highlight") },
        )
        assertEquals(listOf("load", "slab:[0.0, 0.0, 10.0, 10.0]", "highlightAll:[7]"), log)

        st.clear()
        val afterClear = mutableListOf<String>()
        st.snapshot().replay(
            load = { _, _, _ -> afterClear.add("load") },
            slab = { _, _ -> afterClear.add("slab") },
            mesh = { afterClear.add("mesh") },
            partsReset = { afterClear.add("partsReset") },
            partAdd = { afterClear.add("partAdd") },
            highlightAll = { afterClear.add("highlightAll") },
            highlight = { _, _ -> afterClear.add("highlight") },
        )
        assertTrue(afterClear.isEmpty())
    }

    @Test fun partsArrivingWhilePausedOrRacingResumeAreNeverDuplicated() {
        val st = GlRestoreState()
        val mkGroup = { PartGroup(PlotMesh(FloatArray(18), intArrayOf(1, 1, 1), floatArrayOf(0f, 0f, 0f, 1f, 1f, 1f))) }
        val g1 = mkGroup(); val g2 = mkGroup(); val g3 = mkGroup(); val g4 = mkGroup(); val g5 = mkGroup(); val g6 = mkGroup()

        val liveGroups = mutableListOf<PartGroup>()
        val glQueue = mutableListOf<Runnable>()

        // Initial GL creation
        val (first, initSnap, initDeferred) = st.onGlCreated()
        assertTrue(first)
        assertTrue(initDeferred.isEmpty())
        initSnap.replay({ _, _, _ -> }, { _, _ -> }, {}, { liveGroups.clear() }, { liveGroups.add(it) }, {}, { _, _ -> }, withFresh = first)

        // 2 parts arrive while GL is live
        st.updateAndQueue(
            mutate = { st.setPartsUnsafe(listOf(g1, g2)) },
            upload = { liveGroups.add(g1); liveGroups.add(g2) },
            enqueue = { glQueue.add(it) },
        )
        glQueue.forEach { it.run() }; glQueue.clear()
        assertEquals(2, liveGroups.size)

        // Background/pause tears down GL
        assertTrue(st.onGlReleased())
        liveGroups.clear()

        // 3 more parts arrive while paused: stored in restore, NOT queued for live upload
        st.updateAndQueue(
            mutate = { st.setPartsUnsafe(listOf(g1, g2, g3, g4, g5)) },
            upload = { liveGroups.add(g3); liveGroups.add(g4); liveGroups.add(g5) },
            enqueue = { glQueue.add(it) },
        )
        assertTrue(glQueue.isEmpty())
        assertEquals(0, liveGroups.size)

        // Resume recreates GL and replays restore once
        val (resumeFirst, resumeSnap, resumeDeferred) = st.onGlCreated()
        assertFalse(resumeFirst)
        assertTrue(resumeDeferred.isEmpty())
        resumeSnap.replay({ _, _, _ -> }, { _, _ -> }, {}, { liveGroups.clear() }, { liveGroups.add(it) }, {}, { _, _ -> }, withFresh = resumeFirst)
        assertEquals(5, liveGroups.size)

        // 1 more part arrives after resume: queued live and added once (total 6)
        st.updateAndQueue(
            mutate = { st.setPartsUnsafe(listOf(g1, g2, g3, g4, g5, g6)) },
            upload = { liveGroups.add(g6) },
            enqueue = { glQueue.add(it) },
        )
        assertEquals(1, glQueue.size)
        glQueue.forEach { it.run() }; glQueue.clear()
        assertEquals(6, liveGroups.size)
    }

    @Test fun savedEditToSameFamDoesNotReTriggerSpinner() {
        val v1 = PlotFrame("1|/proj|a.kicad_sch@1", floatArrayOf(0f, 0f, 10f, 10f), FloatArray(0), 1600f, listOf(testChunk(1)), emptySet(), "", 1L, fam = "1|/proj|a.kicad_sch")
        val v2 = PlotFrame("1|/proj|a.kicad_sch@2", floatArrayOf(0f, 0f, 10f, 10f), FloatArray(0), 1600f, listOf(testChunk(2)), emptySet(), "", 2L, fam = "1|/proj|a.kicad_sch")
        // Before first draw, spinner stays up
        assertTrue(waitingForFirstDraw(three = false, frame = v1, drawnFam = null))
        // After first draw of this fam, spinner clears
        assertFalse(waitingForFirstDraw(three = false, frame = v1, drawnFam = v1.fam))
        // Saved edit produces a new key with the same fam: old drawing stays visible, no spinner
        assertFalse(waitingForFirstDraw(three = false, frame = v2, drawnFam = v1.fam))
        // Switching to a different file (different fam) waits for its first draw
        val other = PlotFrame("1|/proj|b.kicad_sch@1", floatArrayOf(0f, 0f, 10f, 10f), FloatArray(0), 1600f, listOf(testChunk(3)), emptySet(), "", 3L, fam = "1|/proj|b.kicad_sch")
        assertTrue(waitingForFirstDraw(three = false, frame = other, drawnFam = v1.fam))
    }

    @Test fun emptyDrawingReportsNonNullFamSoSpinnerClears() {
        val emptyFrame = PlotFrame("1|/proj|empty.kicad_sch", floatArrayOf(0f, 0f, 10f, 10f), FloatArray(0), 1600f, emptyList(), emptySet(), "", 1L, fam = "1|/proj|empty.kicad_sch")
        val st = GlRestoreState()
        st.setFrame(emptyFrame, 0x1f6f43)
        var loadedFam: String? = null
        st.snapshot().replay(
            load = { chunks, _, fam ->
                assertTrue(chunks.isEmpty())
                loadedFam = fam
            },
            slab = { _, _ -> },
            mesh = {},
            partsReset = {},
            partAdd = {},
            highlightAll = {},
            highlight = { _, _ -> },
        )
        assertEquals("1|/proj|empty.kicad_sch", loadedFam)
        assertFalse(waitingForFirstDraw(three = false, frame = emptyFrame, drawnFam = loadedFam))
    }

    @Test fun aDrawingThatIsNotThereCoversTheOneBefore() {
        fun frame(none: String, bad: Boolean = false) = PlotFrame("1|/proj|a.kicad_sch", FloatArray(0), FloatArray(0), 0f, emptyList(), emptySet(), none, 1L, badReference = bad)
        assertTrue(coversLastDrawing(three = false, frame = frame("The file is no longer in the folder: a.kicad_sch")))
        assertFalse(coversLastDrawing(three = false, frame = frame("")))
        assertFalse(coversLastDrawing(three = false, frame = null))
        // Retry keeps the last good drawing under it; a 3D model has its own note
        assertFalse(coversLastDrawing(three = false, frame = frame("bad", bad = true)))
        assertFalse(coversLastDrawing(three = true, frame = frame("gone")))
    }
}
