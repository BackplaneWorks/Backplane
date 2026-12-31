package dev.backplane.mobile

import java.io.File
import org.junit.Assert.assertTrue
import org.junit.Test

class AskChoiceTest {
    // The local JVM cannot draw the Compose card.
    @Test fun multiAnswerChoicesReportBothSelectionStates() {
        val views = File("src/main/java/dev/backplane/mobile/DataViews.kt").readText()
        val choice = views.substringAfter("DBtn(fullLbl,").substringBefore("lines = Int.MAX_VALUE")
        assertTrue(choice.contains(".semantics { if (isMulti) this.selected = isOn }"))
    }
}
