package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class UpdateRefusalTest {
    @Test fun updateRefusal() {
        val src = File("src/main/java/dev/backplane/mobile/SettingsScreens.kt").readText()
        val page = src.substringAfter("internal fun UpdateSectionContent()")
        assertEquals(4, page.lines().count { it.contains("fleetAction(\"fleet.update.") })
        assertTrue(page.contains("if (m != \"update.status\") updateError = \"\""))
        assertTrue(page.contains("fleetError = it.message ?: Msg.android_failed_generic"))
        assertTrue(page.contains("DMono(Tr.t(fleetError)"))
        assertTrue(page.contains("DMono(Tr.t(updateError)"))
    }
}
