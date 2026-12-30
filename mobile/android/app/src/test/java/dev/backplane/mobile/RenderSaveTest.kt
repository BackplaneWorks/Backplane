package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class RenderSaveTest {
    @Test fun renderSave() {
        val src = File("src/main/java/dev/backplane/mobile/RenderSheet.kt").readText()
        assertTrue(src.contains("saving = bytes; save.launch(name)"))
        val returned = src.substringAfter("val save = rememberLauncher").substringBefore("if (uri")
        assertTrue(returned.contains("val bytes = saving"))
        assertTrue(returned.contains("saving = null"))
        assertFalse(returned.contains("val bytes = result"))
    }
}
