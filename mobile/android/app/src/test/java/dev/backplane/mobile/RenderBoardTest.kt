package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class RenderBoardTest {
    @Test fun pathsFollowTheShownViewer() {
        assertEquals("opened", renderBoard("Board", "opened", "picked", "default"))
        for (tab in listOf("3D", "Split")) assertEquals("picked", renderBoard(tab, "opened", "picked", "default"))
        assertEquals("default", renderBoard("Board", "", null, "default"))
        assertNull(renderBoard("Schematic", null, "picked", null))
    }

    @Test fun progressStopsForEveryTerminalState() {
        assertTrue(rendering("samples"))
        for (phase in listOf("busy", "failed", "done", "unknown")) assertFalse(rendering(phase))
        assertNull(renderFraction(1, 0))
        assertEquals(0.25f, renderFraction(8, 32)!!, 0.001f)
        assertEquals(1f, renderFraction(50, 32)!!, 0.001f)
    }

    @Test fun standinsNoteFormatsTruncatesAndClears() {
        val two = org.json.JSONObject("""{"count":2,"refs":["C4","U1"]}""")
        assertEquals("No 3D model, drawn as simple shapes (2): C4, U1", renderStandinsText(two))
        val many = org.json.JSONObject("""{"count":15,"refs":["R1","R2"]}""")
        assertEquals("No 3D model, drawn as simple shapes (15): R1, R2…", renderStandinsText(many))
        assertNull(renderStandinsText(null))
        assertNull(renderStandinsText(org.json.JSONObject("""{"phase":"done"}""").optJSONObject("standins")))
        assertNull(renderStandinsText(org.json.JSONObject("""{"phase":"done","standins":null}""").optJSONObject("standins")))
        assertNull(renderStandinsText(org.json.JSONObject("""{"count":0,"refs":[]}""")))
    }
}
