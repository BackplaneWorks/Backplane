package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

// Switching viewers: what the last viewer showed never reaches the next one (the person saw the previous viewer's files after a switch).
class PlotStoreGateTest {
    private val a = "/p/GNSS"; private val b = "/p/ecc83"

    @Test fun twoBoardsSwitchedQuicklyShowOnlyTheSecond() {
        val g = ViewGate<String>()
        g.begin()                                              // board A opens
        assertNull(g.wanted("0|$a|"))                          // its plot waits for the answer
        g.park("0|$a|", "A board")
        assertEquals(listOf("A board"), g.shown(PlotStore.keys("board", a, "")))
        g.begin()                                              // board B, at once
        g.park("0|$a|", "A board, late")                       // A's reply comes after the switch
        g.park("0|$b|", "B board")
        assertEquals("only B's", listOf("B board"), g.shown(PlotStore.keys("board", b, "")))
        assertEquals("A's late plot is dropped", false, g.wanted("0|$a|"))
    }

    @Test fun theAnswerOfAViewerThatWasLeftOpensNothing() {
        // 3D tab, then Mech before the 3D watch was answered: the 3D answer comes late and must not let the board's model into Mech
        val g = ViewGate<String>()
        val threeD = g.begin(); val mech = g.begin()
        g.park("2|$a|", "board model")
        assertEquals(emptyList<String>(), g.shown(PlotStore.keys("3d", a, ""), threeD))
        assertNull("still waiting for Mech's own answer", g.wanted("2|$a|"))
        assertEquals(emptyList<String>(), g.shown(PlotStore.keys("3d", a, "mech/bracket.step"), mech))
        assertEquals(false, g.wanted("2|$a|"))
    }

    @Test fun aModelsPartsWaitBehindItAndAllReachTheView() {
        // the native board mesher's parts come after the model under its key; parked before the answer, none may replace the model
        val g = ViewGate<String> { x, y -> x == "model" && y == "model" }
        g.begin(); g.park("2|$a|", "model"); g.park("2|$a|", "parts"); g.park("2|$a|", "part 1"); g.park("2|$b|", "parts of B")
        assertEquals(listOf("model", "parts", "part 1"), g.shown(PlotStore.keys("3d", a, "")))
        g.begin(); g.park("2|$a|", "parts")   // a `parts` alone (the kept model was the board)
        assertEquals(listOf("parts"), g.shown(PlotStore.keys("3d", a, "")))
    }

    @Test fun aSavedBoardInSplitIsBuiltFromTheBoardNotFromTheSchematic() {
        val held = HeldPieces<String>()
        held.keep("0|$a|", listOf("track", "pad")); held.keep("1|$a|", listOf("wire", "symbol"))   // Split: the schematic came last
        assertEquals("the board's own pieces", listOf("track", "pad"), held.of("0|$a|"))
        held.keep("0|$a|", listOf("track 2", "pad"))
        assertEquals("the schematic keeps its own", listOf("wire", "symbol"), held.of("1|$a|"))
        assertEquals("no picture named: the last one", listOf("track 2", "pad"), held.of(""))
        assertEquals("a picture not held gives nothing", emptyList<String>(), held.of("0|$b|"))
        for (i in 1..4) held.keep("0|/p/$i|", listOf("$i"))
        assertEquals("old pictures go", emptyList<String>(), held.of("1|$a|"))
        held.clear(); assertEquals(emptyList<String>(), held.of(""))
    }

    @Test fun aNamedPieceIsFoundThoughNewOnesPushItOut() {
        val kept = KeptPieces<String>(3)
        assertEquals(emptyMap<String, String>(), kept.take(listOf("a" to "A", "b" to "B", "c" to "C"), emptyList()))
        assertEquals("one never held is not made up", mapOf("a" to "A", "b" to "B"), kept.take(listOf("d" to "D", "e" to "E"), listOf("a", "b", "x")))
        assertEquals("the least used go", listOf("b", "d", "e"), kept.names())
    }

    @Test fun onlyAViewWithA2dPlotNamesPieces() {
        for (k in listOf("board", "schematic", "gerbers", "split", "3d")) assertEquals(k, true, PlotStore.shows2D(k, ""))
        assertEquals(true, PlotStore.shows2D("3d", "/p/a.kicad_pcb"))
        assertEquals("a part has no board beside it", false, PlotStore.shows2D("3d", "mech/a.step"))
        assertEquals(false, PlotStore.shows2D("", ""))
    }

    @Test fun keysAndInlineImagesAcceptWindowsDriveAndUncPaths() {
        val winRoot = "C:\\work\\proj"
        assertEquals(listOf("0|$winRoot|C:\\work\\proj\\a.kicad_pcb"), PlotStore.keys("board", winRoot, "C:\\work\\proj\\a.kicad_pcb"))
        assertEquals(listOf("0|$winRoot|C:/work/proj/a.kicad_pcb"), PlotStore.keys("board", winRoot, "C:/work/proj/a.kicad_pcb"))
        assertEquals(listOf("0|$winRoot|\\\\server\\share\\a.kicad_pcb"), PlotStore.keys("board", winRoot, "\\\\server\\share\\a.kicad_pcb"))
        assertEquals(listOf("1|$winRoot|$winRoot/sch/sub.kicad_sch"), PlotStore.keys("schematic", winRoot, "sch/sub.kicad_sch"))

        assertEquals(true, isHubFileImagePath("/tmp/render.png"))
        assertEquals(true, isHubFileImagePath("C:\\work\\render.png"))
        assertEquals(true, isHubFileImagePath("C:/work/render.png"))
        assertEquals(true, isHubFileImagePath("\\\\server\\share\\render.png"))
        assertEquals(false, isHubFileImagePath("relative/render.png"))
        assertEquals(false, isHubFileImagePath("https://example.com/render.png"))
    }
}
