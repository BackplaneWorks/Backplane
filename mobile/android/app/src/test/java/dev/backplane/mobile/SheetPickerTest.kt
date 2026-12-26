package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Test

class SheetPickerTest {
    @Test
    fun parseSheetsAssignsDistinctInstanceIdsForRepeatedSheetFiles() {
        val rows = parseSheetRows(
            listOf(
                "0\t0\tRoot\t/boards/qpp/quad_power_profiler.kicad_sch",
                "1\t1\tChannel 1\t/boards/qpp/channel.kicad_sch",
                "1\t1\tChannel 2\t/boards/qpp/channel.kicad_sch",
                "1\t1\tChannel 3\t/boards/qpp/channel.kicad_sch",
                "1\t1\tChannel 4\t/boards/qpp/channel.kicad_sch",
            ).joinToString("\n")
        )
        assertEquals(5, rows.size)
        assertEquals(5, rows.map { it.id }.toSet().size)
        assertNotEquals(rows[1].id, rows[2].id)
        assertEquals("Channel 3", activeSheet(rows, "/boards/qpp/channel.kicad_sch", rows[3].id).name)
        assertEquals("Channel 1", activeSheet(rows, "/boards/qpp/channel.kicad_sch", "").name)
        assertEquals("Root", activeSheet(rows, "", "").name)
    }
}
