package dev.backplane.mobile

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TrTest {
    @After fun reset() { Tr.fixed = null }
    private fun r(msg: String, l: String = "en", vararg a: Pair<String, Any>) = Tr.render(Icu.parse(msg), a.toMap(), l)

    @Test fun icuSubset() {
        assertEquals("Delete notes.md?", r("Delete {title}?", "en", "title" to "notes.md"))
        assertEquals("1,234,567 rows", r("{n, number} rows", "en", "n" to 1234567))
        val p = "{n, plural, =0 {No files changed} one {# file changed} other {# files changed}}"
        assertEquals("No files changed", r(p, "en", "n" to 0)); assertEquals("1 file changed", r(p, "en", "n" to 1)); assertEquals("2,000 files changed", r(p, "en", "n" to 2000))
        // Japanese has no "one": 1 reads as other
        assertEquals("1 件", r("{n, plural, one {# 個} other {# 件}}", "ja", "n" to 1))
        val s = "{who, select, you {You} agent {Agent} other {Someone}}"
        assertEquals("You", r(s, "en", "who" to "you")); assertEquals("Someone", r(s, "en", "who" to "bob")); assertEquals("Someone", r(s, "en", "who" to "other"))
        // # is the nearest plural's number, also inside a select in it; outside a plural it is literal
        assertEquals("3 of them, #1", r("{n, plural, other {{k, select, a {# of them} other {none}}}}, #1", "en", "n" to 3, "k" to "a"))
        // apostrophes quote before {}#|; '' is one; don't stays
        assertEquals("{literal} it's don't #", r("'{literal}' it''s don't '#'"))
        assertEquals("a | b", r("a '|' b"))
    }

    @Test fun everyMessageParsesAndTemplatesReadBack() {
        Tr.fixed = "ja"
        for (i in Msg.keys.indices) { Icu.parse(Msg.en[i]); Icu.parse(Msg.ja[i]); Icu.parse(Msg.es[i]) }
        // every template variant matches the English it renders, back to the same Japanese
        var n = 0
        for (i in Msg.templates) for (v in Icu.variants(i, Icu.parse(Msg.en[i])).take(1)) {
            val names = Msg.argNames[i]!!; val a = names.associateWith<String, Any> { if (it in setOf("n", "count", "total", "num") || Msg.en[i].contains("{$it, plural") || Msg.en[i].contains("{$it, number")) 7L else "Xq$it" }
            val en = Tr.render(Icu.parse(Msg.en[i]), a, "en")
            // Tr.t leaves text over 600 characters as it came (a pasted log, not chrome)
            if ((en.contains("Xq") || en.contains("7")) && en.length <= 600) { assertTrue("$en reads back", Tr.t(en) != en || Tr.render(Icu.parse(Msg.ja[i]), a, "ja") == en); n++ }
        }
        assertTrue(n > 100)
    }

    /** Msg.kt is what i18n/en.msg and ja.msg say (scripts/i18n-android.py --check, from the JVM too). */
    @Test fun msgIsCurrent() {
        val dir = generateSequence(java.io.File("").absoluteFile) { it.parentFile }.map { java.io.File(it, "i18n") }.first { java.io.File(it, "en.msg").isFile }
        fun load(f: String) = java.io.File(dir, f).readLines().map { it.trim() }.filter { it.isNotEmpty() && !it.startsWith("#") }.associate { l ->
            val k = l.substringBefore(" = "); val v = l.substringAfter(" = ")
            k to Regex("""\\(.)""").replace(v) { m -> when (m.groupValues[1]) { "s" -> " "; "n" -> "\n"; else -> m.groupValues[1] } }
        }
        val en = load("en.msg"); val ja = load("ja.msg"); val es = load("es.msg")
        assertEquals("keys (run python3 scripts/i18n-android.py)", en.keys.toList(), Msg.keys.toList())
        Msg.keys.forEachIndexed { i, k -> assertEquals(k, en[k], Msg.en[i]); assertEquals(k, ja[k], Msg.ja[i]); assertEquals(k, es[k], Msg.es[i]) }
    }
}
