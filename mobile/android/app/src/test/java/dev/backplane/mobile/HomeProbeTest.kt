package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class HomeProbeTest {
    @Test fun homeProbe() {
        val src = File("src/main/java/dev/backplane/mobile/DataClient.kt").readText()
        assertTrue(HubList.onHome("A", "B", false, 20000L, true, false))
        assertFalse(HubList.onHome("A", "B", false, 0L, true, false))
        val probe = src.substringAfter("val up = answers(home)").substringBefore("close()")
        assertTrue(probe.contains("downSince != outage || homeLink != home"))
        assertTrue(probe.contains("!= main) return@launch"))
        assertTrue(src.substringAfter("val recovered = answers(m)").substringBefore("close()").contains("!isActive || !onHome"))
    }
}
