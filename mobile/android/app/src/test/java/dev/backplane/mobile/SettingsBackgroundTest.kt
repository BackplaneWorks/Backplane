package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class SettingsBackgroundTest {
    @Test fun settingsBackground() {
        val src = File("src/main/java/dev/backplane/mobile/SettingsScreens.kt").readText()
        assertTrue(src.contains("snapshotFlow { foreground && conn == DataClient.Conn.ONLINE }.first { it }"))
        for (screen in listOf("DataMcpViews", "DataMachines", "DataAccounts", "DataRing", "SettingsScreens")) {
            val code = File("src/main/java/dev/backplane/mobile/$screen.kt").readText()
            assertTrue(screen, code.contains("DataClient.awaitVisibleSettings()"))
        }
    }
}
