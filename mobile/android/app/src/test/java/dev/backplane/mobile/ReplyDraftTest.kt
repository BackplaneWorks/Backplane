package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ReplyDraftTest {
    private val a = ReplyDraft.of("msg_A:0:aa", "assistant", "\n  All done:  \n- merged")!!

    @Test fun aReplyWaitsInTheOutboxWithWhatItAnswers() {
        val o = Outbox().push("h", "t1", "make it faster", "c1", ReplyDraft.param(a)).push("h", "t1", "plain", "c2")
        val back = Outbox.decode(o.encode())
        assertEquals(o, back); assertEquals(ReplyDraft.param(a), back.item("c1")?.replyTo); assertNull(back.item("c2")?.replyTo)
        // an outbox written before replies reads back as plain messages
        assertNull(Outbox.decode("""{"v":1,"items":[{"hub":"h","thread":"t1","text":"hi","clientId":"c3"}]}""").item("c3")?.replyTo)
    }

    @Test fun aQuoteIsNotCutInTheMiddleOfAnEmoji() {
        assertEquals("x".repeat(199), ReplyDraft.firstLine("\n" + "x".repeat(199) + "🚀 and more"))
        assertEquals("x".repeat(198) + "🚀", ReplyDraft.firstLine("x".repeat(198) + "🚀 and more"))
        assertEquals("x".repeat(200), ReplyDraft.firstLine("x".repeat(300)))
        assertEquals("", ReplyDraft.firstLine(" \n "))
    }
}
