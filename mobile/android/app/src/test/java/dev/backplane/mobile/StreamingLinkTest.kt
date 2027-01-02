package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

class StreamingLinkTest {
    @Test fun streamingKeepsTouchedLinkAndInlineButtonsUntilRelease() {
        val press = MarkdownPress()
        val first = MarkdownFrame(listOf(MdBlock.P("[open](one.md)")), CopyLookup(null))
        val next = MarkdownFrame(listOf(MdBlock.P("[open](two.md) more")), CopyLookup(emptyList()))
        press.down(first)
        assertSame(first, press.visible(next))
        press.release()
        assertSame(next, press.visible(next))
        press.down(next)
        assertSame(next, press.visible(first))
        press.release()
        assertSame(first, press.visible(first))
    }

    @Test fun pendingLinkStaysOnOriginalHub() {
        val origin = LinkOrigin("demo")
        assertTrue(origin.accepts("demo"))
        assertFalse(origin.accepts("other"))
        assertFalse(origin.accepts(""))
        assertFalse(LinkOrigin("").accepts("demo"))
    }
}
