package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class ProjectGoalTest {
    @Test fun regression() {
        val src = java.io.File("src/main/java/dev/backplane/mobile/DataSections.kt").readText()
        val note = src.substringAfter("private fun ProjectNote(").substringBefore("fun SectionRename")
        assertTrue(note.contains("LaunchedEffect(project, open, DataClient.conn)"))
        assertTrue(note.contains("try { text = load().orEmpty() }"))
        assertTrue(note.contains("DMono(Tr.t(error), dcs.error"))
    }
}
