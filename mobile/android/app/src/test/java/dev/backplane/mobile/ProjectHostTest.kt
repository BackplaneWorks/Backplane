package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class ProjectHostTest {
    @Test fun regression() {
        val src = java.io.File("src/main/java/dev/backplane/mobile/DataSections.kt").readText()
        val tap = src.substringAfter("if (target.needsEnsure)").substringBefore("openViewer(resolvedHost")
        assertTrue(tap.contains("hostError = e.message"))
        assertTrue(tap.contains("ViewerRail.isProjectHome(resolvedHost)"))
        assertEquals(2, tap.split("return@launch").size - 1)
        assertFalse(tap.contains("else target.threadId"))
    }
}
