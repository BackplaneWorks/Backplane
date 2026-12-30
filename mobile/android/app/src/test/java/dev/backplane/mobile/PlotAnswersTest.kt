package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class PlotAnswersTest {
    @Test fun plotAnswers() {
        val src = File("src/main/java/dev/backplane/mobile/DataViewer.kt").readText()
        val plot = src.substringAfter("private fun PlotTab(").substringBefore("private fun ViewChip(")
        for (field in listOf("layers", "refs", "comparing", "menu", "error")) {
            assertTrue(plot.contains("var $field by remember(thread.id, kind, path)"))
        }
        assertTrue(plot.contains("key(thread.id, kind, path) { rememberCoroutineScope() }"))
        assertTrue(plot.contains("LaunchedEffect(thread.id, kind, path, bits)"))
    }
}
