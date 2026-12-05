package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.File

/** `$skill` pills: test/fixtures/skill_pills.json holds the cases every client passes (web/test/skill-pills.test.ts checks the same file), then the composer's own rule. */
class SkillPillsTest {
    private val cases: JSONObject by lazy {
        var f = File("").absoluteFile
        while (!File(f, "test/fixtures/skill_pills.json").exists()) f = f.parentFile
        JSONObject(File(f, "test/fixtures/skill_pills.json").readText())
    }
    private fun each(name: String, run: (JSONObject) -> Unit) { val a = cases.getJSONArray(name); assert(a.length() > 0) { name }; for (i in 0 until a.length()) run(a.getJSONObject(i)) }
    private fun JSONObject.intOrNull(k: String): Int? = if (isNull(k)) null else getInt(k)
    private fun JSONObject.pills(): List<PillRange> = getJSONArray("pills").let { a -> (0 until a.length()).map { a.getJSONArray(it).let { r -> PillRange(r.getInt(0), r.getInt(1)) } } }
    private fun range(a: JSONArray?): PillRange? = a?.let { PillRange(it.getInt(0), it.getInt(1)) }

    @Test fun theWordsOfAText() = each("tokens") { c ->
        val want = c.getJSONArray("want").let { a -> (0 until a.length()).map { a.getJSONArray(it).let { t -> PillToken(t.getInt(0), t.getInt(1), t.getString(2)) } } }
        assertEquals(c.getString("text"), want, SkillPills.skillTokens(c.getString("text")))
    }
    @Test fun theWordBeingTypedStaysText() = each("live") { c ->
        assertEquals(c.getString("why"), c.intOrNull("want"), SkillPills.nextLive(c.intOrNull("prev"), c.getString("old"), c.getString("new"), c.getInt("caret")))
    }
    @Test fun whichWordsArePills() = each("pills") { c ->
        val known = c.getJSONArray("known").let { a -> (0 until a.length()).map { a.getString(it) }.toSet() }
        val want = c.getJSONArray("want").let { a -> (0 until a.length()).map { range(a.getJSONArray(it)) } }
        assertEquals(c.getString("text"), want, SkillPills.pillRanges(c.getString("text"), { it in known }, c.intOrNull("live")))
    }
    @Test fun theCaretAndTheSelectionTreatAPillAsOneThing() {
        each("nearest") { c -> assertEquals(c.toString(), c.getInt("want"), SkillPills.snapNearest(c.pills(), c.getInt("at"))) }
        each("caret") { c -> assertEquals(c.getString("why"), c.getInt("want"), SkillPills.snapCaret(c.pills(), c.getInt("prev"), c.getInt("next"))) }
        each("selection") { c -> assertEquals(c.toString(), range(c.getJSONArray("want")), SkillPills.snapSelection(c.pills(), c.getInt("start"), c.getInt("end"))) }
        each("backspace") { c -> assertEquals(c.toString(), range(c.optJSONArray("want")), SkillPills.backspaceRange(c.pills(), c.getInt("caret"))) }
        each("delete") { c -> assertEquals(c.toString(), range(c.optJSONArray("want")), SkillPills.deleteRange(c.pills(), c.getInt("caret"))) }
        each("step") { c -> assertEquals(c.toString(), c.intOrNull("want"), SkillPills.stepOver(c.pills(), c.getInt("caret"), c.getInt("dir"))) }
    }
    @Test fun offsetsAreUtf16UnitsPastTextThatIsNotAscii() {
        assertEquals(listOf(PillToken(4, 8, "\$pdf")), SkillPills.skillTokens("日本語 \$pdf と"))
        assertEquals(listOf(PillToken(3, 7, "\$pdf")), SkillPills.skillTokens("😀 \$pdf"))
        assertEquals("a no-break space and an ideographic one are white space", 2, SkillPills.skillTokens("a\u00A0\$b\u3000\$c").size)
    }

    // ---- the composer's rule (SkillPills.edit): what it shows for a change the text box reports
    private val known = setOf("\$pdf", "\$made-up")
    private fun v(text: String, start: Int, end: Int = start, composing: Boolean = false) = SkillPills.Value(text, start, end, composing)
    private fun edit(live: Int?, old: SkillPills.Value, new: SkillPills.Value) = SkillPills.edit({ it in known }, live, old, new)
    private fun shown(e: SkillPills.Edit) = Triple(e.text, e.start, e.end)

    @Test fun backspaceAfterAPillRemovesItWhole() {
        val e = edit(null, v("use \$pdf now", 8), v("use \$pd now", 7))
        assertEquals(Triple("use  now", 4, 4), shown(e)); assertEquals(true, e.rewritten); assertNull(e.live)
        // the keyboard was composing the word (it does, with the caret at a word's end): the pill still goes whole
        assertEquals(Triple("use ", 4, 4), shown(edit(null, v("use \$pdf", 8, composing = true), v("use \$pd", 7, composing = true))))
    }
    @Test fun deleteBeforeAPillRemovesItWhole() {
        val e = edit(null, v("use \$pdf now", 4), v("use pdf now", 4))
        assertEquals(Triple("use  now", 4, 4), shown(e)); assertEquals(true, e.rewritten)
    }
    @Test fun backspaceInTheWordBeingTypedOrInAnUnknownWordIsBackspace() {
        val live = edit(4, v("use \$pdf", 8), v("use \$pd", 7))
        assertEquals(Triple("use \$pd", 7, 7), shown(live)); assertEquals(false, live.rewritten); assertEquals(4, live.live)
        val unknown = edit(null, v("use \$HOME", 9), v("use \$HOM", 8))
        assertEquals(Triple("use \$HOM", 8, 8), shown(unknown)); assertEquals(false, unknown.rewritten)
        // one character gone elsewhere, a selection deleted, two characters gone: none is the pill's Backspace
        assertEquals(false, edit(null, v("use \$pdf now", 12), v("use \$pdf no", 11)).rewritten)
        assertEquals(false, edit(null, v("use \$pdf", 7, 8), v("use \$pd", 7)).rewritten)
        assertEquals(false, edit(null, v("use \$pdf", 8), v("use \$p", 6)).rewritten)
    }
    @Test fun aLetterAtAPillsEdgeMakesItTextAgain() {
        val e = edit(null, v("use \$pdf", 8), v("use \$pdfx", 9, composing = true))
        assertEquals(Triple("use \$pdfx", 9, 9), shown(e)); assertEquals(4, e.live); assertEquals(false, e.rewritten)
        // and the space that ends the word makes it a pill at once when it is known
        assertNull(edit(4, v("use \$pdf", 8), v("use \$pdf ", 9)).live)
    }
    @Test fun theCaretNeverRestsInsideAPill() {
        val t = "use \$pdf now"
        assertEquals("Left from its end crosses it", Triple(t, 4, 4), shown(edit(null, v(t, 8), v(t, 7))))
        assertEquals("Right from its start crosses it", Triple(t, 8, 8), shown(edit(null, v(t, 4), v(t, 5))))
        assertEquals("a tap in its first half", Triple(t, 4, 4), shown(edit(null, v(t, 12), v(t, 5))))
        assertEquals("a tap in its second half", Triple(t, 8, 8), shown(edit(null, v(t, 0), v(t, 7))))
        assertEquals("a tap outside", Triple(t, 10, 10), shown(edit(null, v(t, 0), v(t, 10))))
        assertEquals("while the keyboard composes another word too", Triple(t, 8, 8), shown(edit(null, v(t, 12, composing = true), v(t, 7, composing = true))))
    }
    @Test fun aSelectionTakesAPillWhole() {
        val t = "use \$pdf now"
        assertEquals(Triple(t, 2, 8), shown(edit(null, v(t, 2), v(t, 2, 6))))
        assertEquals("dragged backwards: the anchor stays the anchor", Triple(t, 10, 4), shown(edit(null, v(t, 10), v(t, 10, 6))))
        assertEquals(Triple(t, 0, 12), shown(edit(null, v(t, 3), v(t, 0, 12))))
    }
    @Test fun theWordBeingTypedIsNoPillToTheCaret() {
        val t = "use \$pdf"
        assertEquals(Triple(t, 6, 6), shown(edit(4, v(t, 8), v(t, 6)))); assertEquals(4, edit(4, v(t, 8), v(t, 6)).live)
        // the caret leaves it: a pill from then on
        val left = edit(4, v(t, 8), v(t, 2)); assertNull(left.live)
        assertEquals(Triple(t, 8, 8), shown(edit(left.live, v(t, 2), v(t, 7))))
    }
    @Test fun theKeyboardsOwnEditIsKeptWhileItComposes() {
        // the keyboard put its caret inside a known word as part of an edit: left as it is while it composes, snapped when the edit is not the keyboard's
        val composing = edit(null, v("\$pdf -up", 5), v("\$pdf-up", 4, composing = true))
        assertEquals(Triple("\$pdf-up", 4, 4), shown(composing))
        val known2 = setOf("\$pdf-up")
        assertEquals(Triple("\$pdf-up", 4, 4), SkillPills.edit({ it in known2 }, null, v("\$pdf -up", 5), v("\$pdf-up", 4, composing = true)).let(::shown))
        assertEquals(Triple("\$pdf-up", 7, 7), SkillPills.edit({ it in known2 }, null, v("\$pdf -up", 5), v("\$pdf-up", 4)).let(::shown))
    }
    @Test fun aPastedWordIsAPillAtOnceAndPlainTextIsLeftAlone() {
        val e = edit(null, v("use ", 4), v("use \$pdf", 8)); assertNull(e.live); assertEquals(Triple("use \$pdf", 8, 8), shown(e))
        val plain = edit(null, v("hello", 5), v("hello!", 6, composing = true)); assertEquals(Triple("hello!", 6, 6), shown(plain)); assertEquals(false, plain.rewritten)
    }
}
