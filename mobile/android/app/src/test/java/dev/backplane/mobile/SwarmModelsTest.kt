package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class SwarmModelsTest {
    @Test fun regression() {
        val src = java.io.File("src/main/java/dev/backplane/mobile/DataSwarm.kt").readText()
        val form = src.substringAfter("private fun SwarmModels(")
        assertTrue(form.contains("DBtn(Msg.tools_retry, false) { retry++ }"))
        assertEquals(2, form.split("SwarmModels { models = it").size - 1)
        assertTrue(form.contains("LaunchedEffect(retry)"))
    }
}
