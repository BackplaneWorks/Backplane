package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class PlanNoteTest {
    @Test fun planNote() {
        val src = File("src/main/java/dev/backplane/mobile/DataPlanFloorplanner.kt").readText()
        val press = src.substringAfter("DBtn(Msg.gpui_mgmt_plan_addnote").substringBefore("private fun PlanMiniChip")
        assertTrue(src.contains("onNote: suspend (String) -> Unit"))
        assertTrue(press.contains("!saving && note.isNotBlank()"))
        val submit = press.indexOf("onNote(sent.trim())")
        assertTrue(submit >= 0 && press.indexOf("if (note == sent)") > submit)
        assertTrue(press.contains("finally { saving = false }"))
    }
}
