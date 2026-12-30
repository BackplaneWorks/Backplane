package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class SwarmReadTest {
    @Test fun regression() {
        val src = java.io.File("src/main/java/dev/backplane/mobile/DataSwarm.kt").readText()
        val board = src.substringAfter("private fun SwarmBody").substringBefore("if (b == null) { DMono(Msg.viewer_loading")
        assertTrue(board.contains("LaunchedEffect(room, DataClient.conn, retry)"))
        assertTrue(board.contains("if (b == null && err.isNotEmpty())"))
        assertTrue(board.contains("DBtn(Msg.tools_retry"))
        assertFalse(board.contains("gone = true"))
    }
}
