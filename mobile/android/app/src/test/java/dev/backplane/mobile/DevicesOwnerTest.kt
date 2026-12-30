package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class DevicesOwnerTest {
    @Test fun regression() {
        val src = java.io.File("src/main/java/dev/backplane/mobile/DataDevices.kt").readText()
        assertTrue(src.contains("if (owner == DataClient.hubAddr) key(owner)"))
        assertTrue(src.contains("DataDevices.act(owner, action, value)"))
        val press = src.substringAfter("suspend fun act(").substringBefore("DataClient.call(")
        assertTrue(press.contains("if (h != DataClient.hubAddr || h != keep.hub) return"))
    }
}
