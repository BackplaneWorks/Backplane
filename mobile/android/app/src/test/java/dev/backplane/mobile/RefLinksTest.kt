package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class RefLinksTest {
    private val t = "t1798070661-6620107"
    private val uri = "backplane://thread/$t"
    private val links = listOf(
        DNamedLink(uri, "thread", "%Backplane · KiCad Parity W3", "Backplane", "ok"),
        DNamedLink("backplane://thread/lab~t1798070661-1", "thread", "Thread on another machine", state = "missing"),
        DNamedLink("backplane://thread/t1798070661-9", "thread", "%Rover · Motor [v2]", "Rover", "ok", "backplane://thread/L~t1798070661-9"),
    )
    private val words: RefWords = { kind, missing, away -> "$kind/$missing/$away" }
    private fun md(s: String, images: List<String> = emptyList()) = nameLinks(s, links, images, words)

    @Test fun every_spelling_is_the_name() {
        for (s in listOf(t, "`$t`", uri, "[$t]($uri)", "[`$t`]($uri)", "[]($uri)", "backplane://open?thread=$t"))
            assertEquals("see [%Backplane · KiCad Parity W3]($uri).", md("see $s."))
        assertEquals("**[%Backplane · KiCad Parity W3]($uri)**", md("**$t**"))
    }
    @Test fun the_authors_words_stay_under_the_project() {
        assertEquals("[%Backplane · the run]($uri#m2)", md("[the run]($uri#m2)"))
        assertEquals("[Backplane parity]($uri)", md("[Backplane parity]($uri)"))
    }
    @Test fun a_far_message_opens_through_its_link_and_marks_are_plain() =
        assertEquals("[%Rover · Motor \\[v2\\]](backplane://thread/L~t1798070661-9)", md("t1798070661-9"))
    @Test fun no_id_is_shown_without_a_name() {
        assertEquals("[thread/true/true](backplane://thread/lab~t1798070661-1)", md("lab~t1798070661-1"))
        assertEquals("[room/false/false](backplane://room/r1798070661-1)", md("r1798070661-1"))
    }
    @Test fun code_and_other_text_keep_their_bytes() {
        for (s in listOf("```\n$t\n```", "~~~sh\n$t\n~~~", "`cat $t.log`", "foo-$t", "t123-4 git-123", "[a](https://example.com/$t)", "\\[x](y)", "a * b")) assertEquals(s, md(s))
    }
    @Test fun a_picture_that_is_drawn_is_its_words() {
        assertEquals("[the top side](/home/user/top.png)", md("![pending: the top side](/home/user/top.png)", listOf("/home/user/top.png")))
        assertEquals("[top.png](/home/user/top.png)", md("![pending](/home/user/top.png)", listOf("/home/user/top.png")))
        assertEquals("![x](/s/a.png)", md("![x](/s/a.png)", listOf("/home/user/top.png")))
    }
    @Test fun a_persons_plain_text() {
        val n = nameText("look at $t, and /a/b.md", links, words)
        assertEquals("look at %Backplane · KiCad Parity W3, and /a/b.md", n.text)
        assertEquals(listOf("look at " to null, "%Backplane · KiCad Parity W3" to uri, ", and " to null, "/a/b.md" to "bppath:/a/b.md"), namedRuns(n))
        assertFalse(nameText("x $t y", emptyList(), words).text.contains(t))
    }
    @Test fun the_waits_grow() = assertEquals(listOf(1000L, 2000L, 30_000L, 30_000L), listOf(0, 1, 5, 90).map(::pictureAgainMs))
}
