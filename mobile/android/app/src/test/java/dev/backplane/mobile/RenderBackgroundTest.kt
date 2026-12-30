package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class RenderBackgroundTest {
    @Test fun renderBackground() {
        val src = File("src/main/java/dev/backplane/mobile/RenderSheet.kt").readText()
        val watch = src.substringAfter("delay(900)").substringBefore("LaunchedEffect(request)")
        assertTrue(watch.substringBefore("DataClient.call").contains("snapshotFlow { DataClient.foreground && DataClient.conn == DataClient.Conn.ONLINE }.first { it }"))
        assertTrue(watch.substringBefore("request++").contains("if (!DataClient.foreground) continue"))
    }
}
