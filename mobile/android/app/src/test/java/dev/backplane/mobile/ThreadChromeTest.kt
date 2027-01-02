package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ThreadChromeTest {
    private fun row(text: String, failed: Boolean = false) = QRow("m-$text", "queued", text, emptyList(), if (failed) DDelivery("refused", "k", emptyMap(), "attention", emptyList()) else null)
    private fun job(title: String, act: String = "") = DWorkRow(title, "shell", "running", "", act, "", "")

    @Test fun nothingToSayTakesNoLine() {
        assertNull(TrayLine.of(emptyList(), null))
        // work that is over is no reason to take a line from the chat
        assertNull(TrayLine.of(emptyList(), DWork("done", 0, listOf(job("build")))))
    }

    @Test fun refusedComesBeforeQueuedBeforeWork() {
        val work = DWork("2 running", 2, listOf(job("over"), job("tests", "stop")))
        assertEquals(TrayLine(TrayLine.Kind.WORK, 0, 2, "tests"), TrayLine.of(emptyList(), work))
        assertEquals(TrayLine(TrayLine.Kind.QUEUED, 2, 2, "a"), TrayLine.of(listOf(row("a"), row("b")), work))
        assertEquals(TrayLine(TrayLine.Kind.REFUSED, 1, 2, "b"), TrayLine.of(listOf(row("a"), row("b", failed = true)), work))
    }

    @Test fun theHintNamesTheModel() {
        assertEquals("opus", chipModelName("claude / opus / high", "claude-opus-5-6"))
        assertEquals("opus", chipModelName("claude / opus · 98%", ""))
        assertEquals("sonnet", chipModelName("", "sonnet"))
        assertEquals("", chipModelName("codex / default / auto", ""))
        assertEquals("", chipModelName("", ""))
    }
}
