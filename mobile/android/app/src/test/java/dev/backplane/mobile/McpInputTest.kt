package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class McpInputTest {
    @Test fun mcpInput() {
        val src = File("src/main/java/dev/backplane/mobile/DataMcp.kt").readText()
        val form = McpForm()
        form.typeVault("row", "first")
        val submitted = form.vault("row")
        form.typeVault("row", "second")
        assertNotEquals(submitted, form.vault("row"))
        assertTrue(src.contains("if (form.vault(key) == v) form.forgetVault(key)"))
    }
}
