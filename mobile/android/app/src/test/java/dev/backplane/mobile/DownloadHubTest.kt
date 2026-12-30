package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class DownloadHubTest {
    @Test fun downloadHub() {
        val src = File("src/main/java/dev/backplane/mobile/Downloads.kt").readText()
        assertTrue(src.contains("Pairing.key(it) == row.hub"))
        assertTrue(src.contains("if (r.hub != DataClient.hubAddr) return"))
        assertTrue(src.contains("Downloads.rows.filter { it.hub == DataClient.hubAddr }"))
        assertTrue(src.contains("val key = \"\$hub \$route?\$query\""))
        assertEquals(2, src.lines().count { it.contains("DownloadRow.State.RUN,") && it.contains("hub =") })
    }
}
