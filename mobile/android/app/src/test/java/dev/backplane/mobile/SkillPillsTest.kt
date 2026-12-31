package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.File

/** Reference pills (`@bot >thread %project #room &model ~machine $skill`): test/fixtures/skill_pills.json holds the cases every client passes (web/test/skill-pills.test.ts checks the same file), then the composer's own rule. */
class SkillPillsTest {
    @Test fun positionalEditPreservesThePrompt() {
        val menu = CommandMenu(5, 10, "", "", false, listOf(CommandMenu.Item("A B", "", "\"A B\" ")))
        val result = menu.pick("/cmd part tail", 0)!!
        assertEquals("/cmd \"A B\" tail", result.text)
        assertEquals(11, result.selection.end)
        assertNull(menu.pick("/cmd", 0))
    }

    @Test fun machineScopeTracksPositionsAndRemoval() {
        fun scope(text: String) = SkillPills.machineScope(SkillPills.pillTokens(text))
        assertEquals("%boards ~west", scope("use %boards on ~west &model"))
        assertEquals("~west >fix ~local %boards", scope("~west >fix ~local %boards"))
        assertEquals("", scope("%boards"))
    }
    @Test fun activeQueryAndPickUseTheCaretAndStopAtPunctuation() {
        fun field(text: String, at: Int = text.length) = androidx.compose.ui.text.input.TextFieldValue(text, androidx.compose.ui.text.TextRange(at))
        for (invalid in listOf("user@example.com", "100%off", "\$a.b", "~/src", "~user/src", "link~id", "~~strike~~")) assertNull(mentionToken(field(invalid)))
        for ((text, at, chosen, expected) in listOf(
            listOf("~mac.lo %project &claude/opus", "7", "~studio", "~studio %project &claude/opus"),
            listOf("@bob.x later", "3", "@bot", "@bot later"),
            listOf("\$kag,", "2", "\$skill", "\$skill ,")
        )) {
            val query = mentionToken(field(text, at.toInt()))!!
            assertEquals(expected, query.complete(text, chosen).text)
        }
        val chosen = mentionToken(field("\$"))!!.complete("\$", "\$first")
        val second = field(chosen.text + "%")
        val next = field(second.text + " ~")
        assertEquals('%', mentionToken(second)?.sigil)
        assertEquals('~', mentionToken(next)?.sigil)
        assertEquals(mentionToken(next)?.start, mentionToken(field(next.text + "w"))?.start)
        for (name in listOf("müller", "Привет", "日本", "한글", "٣")) assertEquals(name, mentionToken(field("see @$name"))?.query)
        assertNull(mentionToken(field("@müller!")))
    }

    private val cases: JSONObject by lazy {
        var f = File("").absoluteFile
        while (!File(f, "test/fixtures/skill_pills.json").exists()) f = f.parentFile
        JSONObject(File(f, "test/fixtures/skill_pills.json").readText())
    }
    private fun each(name: String, run: (JSONObject) -> Unit) { val a = cases.getJSONArray(name); assert(a.length() > 0) { name }; for (i in 0 until a.length()) run(a.getJSONObject(i)) }
    private fun JSONObject.intOrNull(k: String): Int? = if (isNull(k)) null else getInt(k)
    private fun JSONObject.pills(): List<PillRange> = getJSONArray("pills").let { a -> (0 until a.length()).map { a.getJSONArray(it).let { r -> PillRange(r.getInt(0), r.getInt(1)) } } }
    private fun range(a: JSONArray?): PillRange? = a?.let { PillRange(it.getInt(0), it.getInt(1)) }

    private fun JSONObject.want(): List<PillToken> = getJSONArray("want").let { a -> (0 until a.length()).map { a.getJSONArray(it).let { t -> PillToken(t.getInt(0), t.getInt(1), t.getString(2)) } } }
    private val otherSigil = Regex("[@>%#&~]")

    @Test fun theWordsOfAText() = each("tokens") { c ->
        assertEquals(c.getString("text"), c.want(), SkillPills.skillTokens(c.getString("text")))
        // a text with `$` words only: the same words
        if (!otherSigil.containsMatchIn(c.getString("text"))) assertEquals(c.getString("text"), c.want(), SkillPills.pillTokens(c.getString("text")))
    }
    @Test fun whichWordsArePills() = each("pills") { c ->
        val known = c.getJSONArray("known").let { a -> (0 until a.length()).map { a.getString(it) }.toSet() }
        val want = c.getJSONArray("want").let { a -> (0 until a.length()).map { range(a.getJSONArray(it)) } }
        assertEquals(c.getString("text"), want, SkillPills.pillRanges(c.getString("text"), { it in known }, c.intOrNull("live")))
    }
    @Test fun offsetsAreUtf16UnitsPastTextThatIsNotAscii() {
        assertEquals(listOf(PillToken(4, 8, "\$pdf")), SkillPills.skillTokens("日本語 \$pdf と"))
        assertEquals(listOf(PillToken(3, 7, "\$pdf")), SkillPills.skillTokens("😀 \$pdf"))
        assertEquals("a no-break space and an ideographic one are white space", 2, SkillPills.skillTokens("a\u00A0\$b\u3000\$c").size)
    }

    // ---- what the hub says of the words (data/1 `refs`)
    private fun refs(json: String) = parseEntry(JSONObject("""{"id":"u1","kind":"user","text":"x","at":1,"refs":$json}""")).refs

    // ---- the composer's rule (SkillPills.edit): what it shows for a change the text box reports
    private val known = setOf("\$pdf", "\$made-up")
    private fun v(text: String, start: Int, end: Int = start, composing: Boolean = false) = SkillPills.Value(text, start, end, composing)
    private fun edit(live: Int?, old: SkillPills.Value, new: SkillPills.Value) = SkillPills.edit({ it in known }, live, old, new)
    private fun shown(e: SkillPills.Edit) = Triple(e.text, e.start, e.end)

    @Test fun theCaretNeverRestsInsideAPill() {
        val t = "use \$pdf now"
        assertEquals("Left from its end crosses it", Triple(t, 4, 4), shown(edit(null, v(t, 8), v(t, 7))))
        assertEquals("Right from its start crosses it", Triple(t, 8, 8), shown(edit(null, v(t, 4), v(t, 5))))
        assertEquals("a tap in its first half", Triple(t, 4, 4), shown(edit(null, v(t, 12), v(t, 5))))
        assertEquals("a tap in its second half", Triple(t, 8, 8), shown(edit(null, v(t, 0), v(t, 7))))
        assertEquals("a tap outside", Triple(t, 10, 10), shown(edit(null, v(t, 0), v(t, 10))))
        assertEquals("while the keyboard composes another word too", Triple(t, 8, 8), shown(edit(null, v(t, 12, composing = true), v(t, 7, composing = true))))
    }
    @Test fun theKeyboardsOwnEditIsKeptWhileItComposes() {
        // the keyboard put its caret inside a known word as part of an edit: left as it is while it composes, snapped when the edit is not the keyboard's
        val composing = edit(null, v("\$pdf -up", 5), v("\$pdf-up", 4, composing = true))
        assertEquals(Triple("\$pdf-up", 4, 4), shown(composing))
        val known2 = setOf("\$pdf-up")
        assertEquals(Triple("\$pdf-up", 4, 4), SkillPills.edit({ it in known2 }, null, v("\$pdf -up", 5), v("\$pdf-up", 4, composing = true)).let(::shown))
        assertEquals(Triple("\$pdf-up", 7, 7), SkillPills.edit({ it in known2 }, null, v("\$pdf -up", 5), v("\$pdf-up", 4)).let(::shown))
    }
}
