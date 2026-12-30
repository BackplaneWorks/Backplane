package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class UsageRefreshTest {
    @Test fun regression() {
        val src = java.io.File("src/main/java/dev/backplane/mobile/UsageSheet.kt").readText()
        val dialog = src.substringAfter("internal fun UsageSheetDialog").substringBefore("payload != null -> UsageSheetContent")
        assertTrue(dialog.substringAfter("if (payload != null && error.isNotEmpty())", "").contains("Text(streamed(error)"))
    }
}
