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
}
