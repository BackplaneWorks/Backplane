package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class ThreadPerfParityTest {
    private fun entry(id: String, text: String, live: Boolean = false) =
        DEntry(id = id, kind = "assistant", text = text, at = 1_700_000_000_000L, live = live)

    @Test
    fun `coalesceTextDeltas batches multiple deltas into one pass and preserves untouched entries`() {
        val e1 = entry("e1", "first")
        val e2 = entry("e2", "hello ", live = true)
        val list = listOf(e1, e2)

        // No matching delta returns the exact same list reference
        assertSame(list, coalesceTextDeltas(list, emptyMap()))
        assertSame(list, coalesceTextDeltas(list, mapOf("e999" to "ignored")))

        val out = coalesceTextDeltas(list, mapOf("e2" to "world!"))
        assertEquals(2, out.size)
        assertSame(e1, out[0])
        assertEquals("hello world!", out[1].text)
        assertEquals(true, out[1].live)
    }
}
