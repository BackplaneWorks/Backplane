package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Test

class LinkGrammarTest {
    private fun kinds(t: String) = linkRuns(t).mapNotNull { (text, url) -> url?.let { "$it|$text" } }

    @Test fun paths() {
        assertEquals(listOf("bppath:src/x.rs:12|src/x.rs:12"), kinds("see src/x.rs:12 now"))
        assertEquals(listOf("bppath:src/x.rs|src/x.rs"), kinds("in (src/x.rs)."))
        assertEquals(listOf("bppath:/home/h/proj/src/a.kt:3:4|/home/h/proj/src/a.kt:3:4"), kinds("/home/h/proj/src/a.kt:3:4,"))
        assertEquals(listOf("bppath:README.md|README.md"), kinds("see README.md."))
        assertEquals(listOf("bppath:src/x.rs#L40-L50|src/x.rs#L40-L50"), kinds("src/x.rs#L40-L50"))
    }
    @Test fun prose_is_not_a_link() {
        assertEquals(emptyList<String>(), kinds("and/or TCP/IP 1/2 e.g. i.e. v1.2.3 a.b"))
        assertEquals(emptyList<String>(), kinds("snake_case_word and foo/bar"))
        assertEquals(emptyList<String>(), kinds("ids 1700000000-1 and 20261107"))
        assertEquals(emptyList<String>(), kinds("x me@x"))
    }
    @Test fun web_and_backplane() {
        assertEquals(listOf("https://example.com/a_(b)|https://example.com/a_(b)"), kinds("visit https://example.com/a_(b)). ok"))
        assertEquals(listOf("backplane://thread/lab~t9|backplane://thread/lab~t9"), kinds("(backplane://thread/lab~t9)"))
        assertEquals(listOf("backplane://conv/room%3Aabc|backplane://conv/room%3Aabc"), kinds("backplane://conv/room%3Aabc"))
    }
    @Test fun relative_paths_scoped_when_disallowed() {
        val tok = "0123456789abcdef0123456789abcdef0123456789abcdef"
        fun kindsNoRel(t: String) = linkRuns(t, allowRelativePaths = false).mapNotNull { (text, url) -> url?.let { "$it|$text" } }
        assertEquals(emptyList<String>(), kindsNoRel("see src/x.rs:12 and README.md now"))
        assertEquals(
            listOf(
                "bppath:/home/user/proj/a.rs|/home/user/proj/a.rs",
                "bppath:/s/$tok/a.md|/s/$tok/a.md",
                "https://example.com|https://example.com",
            ),
            kindsNoRel("see /home/user/proj/a.rs and /s/$tok/a.md and https://example.com"),
        )
        assertEquals(null, linkTargetUrl("src/x.rs", allowRelativePaths = false))
        assertEquals(null, linkTargetUrl("./foo.md", allowRelativePaths = false))
        assertEquals("bppath:/home/user/a.rs", linkTargetUrl("/home/user/a.rs", allowRelativePaths = false))
    }
    @Test fun markdown_relative_and_sandbox_links() {
        assertEquals("bppath:docs/My Spec.md", linkTargetUrl("docs/My%20Spec.md"))
        assertEquals("bppath:docs/guide.md", linkTargetUrl("docs/guide.md#overview"))
        assertEquals("bppath:src/main.rs#L42", linkTargetUrl("src/main.rs#L42"))
        assertEquals("bppath:../README.md", linkTargetUrl("../README.md"))
        assertEquals("bppath:Makefile", linkTargetUrl("Makefile"))
        assertEquals("bppath:scripts/build", linkTargetUrl("scripts/build"))
        assertEquals("bppath:part.stl", linkTargetUrl("part.stl"))
        assertEquals("bppath:fab/board.gbr", linkTargetUrl("fab/board.gbr"))
        assertEquals(null, linkTargetUrl("#section-heading"))
        assertEquals(null, linkTargetUrl("javascript:alert(1)"))
        assertEquals(null, linkTargetUrl("mailto:user@example.com").takeIf { it?.startsWith("bppath:") == true })
        assertEquals("mailto:user@example.com", linkTargetUrl("mailto:user@example.com"))
        assertEquals("https://example.com/a", linkTargetUrl("https://example.com/a"))
        assertEquals("/tmp/parts/bracket.step", sandboxUrlPath("sandbox:/tmp/parts/bracket.step"))
        assertEquals("/tmp/parts/My Doc.pdf", sandboxUrlPath("sandbox:///tmp/parts/My%20Doc.pdf"))
        assertEquals("bppath:/tmp/parts/bracket.step", linkTargetUrl("sandbox:/tmp/parts/bracket.step"))
        assertEquals("bppath:/tmp/parts/bracket.step", linkTargetUrl("sandbox:/tmp/parts/bracket.step", allowRelativePaths = false))
        assertEquals(listOf("bppath:part.stl|part.stl"), kinds("print part.stl next"))
        assertEquals(listOf("bppath:fab/top.gbr|fab/top.gbr"), kinds("check fab/top.gbr now"))
        assertEquals(listOf("bppath:output/report.xlsx|output/report.xlsx"), kinds("see output/report.xlsx"))
    }
}
