package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AeThemeTest {
    @Test
    fun darkAndLightPalettesMatchAmericanEmbeddedJsons() {
        assertEquals(0x1e1e1e, AeTheme.background(light = false, frameKey = "0|/p/a.kicad_pcb"))
        assertEquals(0x1e1e1e, AeTheme.background(light = false, frameKey = "1|/p/a.kicad_sch"))
        assertEquals(0xf5f5f5, AeTheme.background(light = true, frameKey = "0|/p/a.kicad_pcb"))
        assertEquals(0xf5f5f5, AeTheme.background(light = true, frameKey = "1|/p/a.kicad_sch"))

        val darkBoard = AeTheme.look(light = false, frameKey = "0|/p/a.kicad_pcb")
        val lightBoard = AeTheme.look(light = true, frameKey = "0|/p/a.kicad_pcb")
        assertEquals(25, darkBoard.size)
        assertEquals(25, lightBoard.size)
        assertEquals(0xe07a5f, darkBoard[12]) // F.Cu dark
        assertEquals(0xbf0a30, lightBoard[12]) // F.Cu light
        assertEquals(0x7eb8da, darkBoard[5])  // B.Cu dark
        assertEquals(0x002868, lightBoard[5]) // B.Cu light
        assertEquals(0x1e1e1e, darkBoard[24]) // hole dark
        assertEquals(0xf5f5f5, lightBoard[24]) // hole light

        val darkSch = AeTheme.look(light = false, frameKey = "1|/p/a.kicad_sch")
        val lightSch = AeTheme.look(light = true, frameKey = "1|/p/a.kicad_sch")
        assertEquals(24, darkSch.size)
        assertEquals(24, lightSch.size)
        assertEquals(0x8fbcbb, darkSch[14]) // wire dark
        assertEquals(0x3d7a7a, lightSch[14]) // wire light
        assertEquals(0xe07a5f, darkSch[6])  // component_outline dark
        assertEquals(0xbf0a30, lightSch[6]) // component_outline light
    }

    @Test
    fun schematicDetectionHandlesPlainAndDiffKinds() {
        assertFalse(AeTheme.isSchematic("0|/p/a.kicad_pcb"))
        assertTrue(AeTheme.isSchematic("1|/p/a.kicad_sch"))
        assertFalse(AeTheme.isSchematic("2|/p/gerbers"))
        assertTrue(AeTheme.isSchematic("9|/p/a.kicad_sch"))
    }
}
