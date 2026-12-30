package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class AccountRefusalTest {
    @Test fun accountRefusal() {
        val src = File("src/main/java/dev/backplane/mobile/DataAccounts.kt").readText()
        val screen = src.substringAfter("internal fun AccountScreen(")
        assertFalse(screen.substringAfter("suspend fun load()").substringBefore("suspend fun act(").contains("actionError"))
        assertTrue(screen.contains("actionError = e.message ?: Msg.android_failed_generic; load()"))
        assertTrue(screen.contains("val problem = actionError.ifEmpty { failure }"))
        assertTrue(screen.substringAfter("suspend fun act(").contains("actionError = \"\""))
    }
}
