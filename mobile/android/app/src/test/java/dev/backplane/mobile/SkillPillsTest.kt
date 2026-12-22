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
    @Test fun bareHintAtEachUtf16Boundary() {
        for (prefix in listOf("", "hello ", "\$first ", "%proj ", "@bot ", "🧭\n", "(", "word,")) {
            for (sigil in "@>%#&~$") {
                val field = androidx.compose.ui.text.input.TextFieldValue(prefix + sigil + "follow",
                    androidx.compose.ui.text.TextRange(prefix.length + 1))
                assertEquals(MentionToken(sigil, "", prefix.length, field.text.length), mentionToken(field))
            }
        }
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
    @Test fun theWordsOfTheOtherSigilsAndAllOfThemTogether() {
        each("words") { c -> assertEquals(c.getString("text"), c.want(), SkillPills.refTokens(c.getString("text"))) }
        each("all") { c -> assertEquals(c.getString("text"), c.want(), SkillPills.pillTokens(c.getString("text"))) }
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

    @Test fun aNoBreakSpaceEndsAWordOfAnotherSigilToo() {
        assertEquals(listOf(PillToken(4, 8, "@bub"), PillToken(9, 14, ">だめ-x")), SkillPills.refTokens("日本語\u3000@bub\u00A0>だめ-x"))
    }

    // ---- what the hub says of the words (data/1 `refs`)
    private fun refs(json: String) = parseEntry(JSONObject("""{"id":"u1","kind":"user","text":"x","at":1,"refs":$json}""")).refs
    @Test fun anEntrysRefsOfEveryKind() {
        val got = refs("""[
            {"word":"@bub","kind":"bot","id":"b1-1","label":"Bub","desc":"Answers mail"},
            {"word":">fix-perf-lag","kind":"thread","id":"t1-1","label":"Fix perf lag","desc":"Profiling the render loop"},
            {"word":"%rocket-lab","kind":"project","id":"p1","label":"Rocket Lab","desc":"/home/user/rocket"},
            {"word":"#ops","kind":"room","id":"r1-2","label":"ops","desc":""},
            {"word":"~desk","kind":"machine","id":"","label":"desk","desc":""},
            {"word":"&claude/opus","kind":"model","id":"","label":"Opus"},
            {"word":"${'$'}pdf","kind":"skill","id":"","label":"pdf","name":"pdf","note":"","state":"file","desc":"Reads PDFs","path":"/home/user/skills/pdf/SKILL.md"}
        ]""")
        assertEquals(listOf(
            DPillRef("@bub", "bot", "b1-1", "Bub", "Answers mail"),
            DPillRef(">fix-perf-lag", "thread", "t1-1", "Fix perf lag", "Profiling the render loop"),
            DPillRef("%rocket-lab", "project", "p1", "Rocket Lab", "/home/user/rocket"),
            DPillRef("#ops", "room", "r1-2", "ops"),
            DPillRef("~desk", "machine", "", "desk"),
            DPillRef("&claude/opus", "model", "", "Opus"),
            DPillRef("\$pdf", "skill", "", "pdf", "Reads PDFs", "file"),
        ), got)
        assertEquals(listOf(false, false, false, false, false, false, true), got.map { it.skill })
        assertEquals("only a skill that names nothing is missing", listOf(false, true), refs("""[{"word":"@bub","kind":"bot","id":"b1","label":"Bub"},{"word":"${'$'}made-up","kind":"skill","name":"made-up","state":"missing"}]""").map { it.missing })
    }
    @Test fun aRefThisAppCannotDrawStaysText() {
        // a kind from a newer hub, a kind on another sigil's word, a bare sigil, no word at all
        assertEquals(emptyList<DPillRef>(), refs("""[{"word":"^x","kind":"routine","id":"o1","label":"X"},{"word":"@bub","kind":"thread","id":"t1","label":"Bub"},{"word":"@","kind":"bot","id":"b1","label":""},{"kind":"bot","id":"b1"}]"""))
        assertEquals(emptyList<DPillRef>(), parseEntry(JSONObject("""{"id":"u1","kind":"user","text":"x","at":1}""")).refs)
        // a skill from a hub that says only its label, a model with no label: named by what there is
        assertEquals(listOf(DPillRef("\$pdf", "skill", "", "pdf", "", "ok"), DPillRef("&claude/opus", "model", "", "claude/opus")), refs("""[{"word":"${'$'}pdf","kind":"skill","label":"pdf"},{"word":"&claude/opus","kind":"model"}]"""))
    }
    @Test fun whatOpenOpens() {
        assertEquals("backplane://thread/t1-1", DPillRef(">a", "thread", "t1-1", "A").link)
        assertEquals("backplane://project/p1", DPillRef("%a", "project", "p1", "A").link)
        assertEquals("backplane://bot/b1-1", DPillRef("@a", "bot", "b1-1", "A").link)
        assertEquals("backplane://room/r1-2", DPillRef("#a", "room", "r1-2", "A").link)
        assertEquals("an id is one path segment", "backplane://thread/desk~t1%2F2%20x", DPillRef(">a", "thread", "desk~t1/2 x", "A").link)
        // nothing to open: no id, a model, a machine, a skill
        assertNull(DPillRef(">a", "thread", "", "A").link); assertNull(DPillRef("&a", "model", "m", "A").link)
        assertNull(DPillRef("~a", "machine", "m", "A").link); assertNull(DPillRef("\$a", "skill", "s", "a", "", "ok").link)
    }
    @Test fun aPillsBoxKeepsClearOfTheNextWord() {
        // a proportional font's narrow space: all of it but 1.5 stays the box's; a wide (mono) space and a line's edge: the widest reach
        assertEquals(2f, SkillPills.reach(3.5f, 1.5f, 1f, 2.5f), 0.001f)
        assertEquals(2.5f, SkillPills.reach(8.4f, 1.5f, 1f, 2.5f), 0.001f)
        assertEquals(2.5f, SkillPills.reach(null, 1.5f, 1f, 2.5f), 0.001f)
        assertEquals("never less than against a bracket", 1f, SkillPills.reach(2f, 1.5f, 1f, 2.5f), 0.001f)
        // two pills with one space between them: each takes half of what is left, so their boxes do not touch
        assertEquals(1.1f, SkillPills.reach(3.7f, 1.5f, 1f, 2.5f, shared = true), 0.001f)
        assertEquals(2.5f, SkillPills.reach(8.4f, 1.5f, 1f, 2.5f, shared = true), 0.001f)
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
    @Test fun everySigilsPillIsOneThingToTheComposer() {
        val all = setOf("@bub", ">fix-perf-lag", "%rocket-lab", "#ops", "&claude/opus-4.5", "~desk", "\$pdf")
        fun ed(live: Int?, old: SkillPills.Value, new: SkillPills.Value) = SkillPills.edit({ it in all }, live, old, new)
        val t = "ask @bub in #ops on %rocket-lab"
        assertEquals("Backspace after a bot's pill", Triple("ask  in #ops on %rocket-lab", 4, 4), shown(ed(null, v(t, 8), v("ask @bu in #ops on %rocket-lab", 7))))
        assertEquals("Delete before a room's pill", Triple("ask @bub in  on %rocket-lab", 12, 12), shown(ed(null, v(t, 12), v("ask @bub in ops on %rocket-lab", 12))))
        assertEquals("a tap inside a project's pill", Triple(t, 31, 31), shown(ed(null, v(t, 0), v(t, 28))))
        assertEquals("a selection takes two pills whole", Triple(t, 4, 16), shown(ed(null, v(t, 6), v(t, 6, 14))))
        assertEquals("Left across a model's pill, its dot and slash inside", Triple("&claude/opus-4.5 x", 0, 0), shown(ed(null, v("&claude/opus-4.5 x", 16), v("&claude/opus-4.5 x", 15))))
        // the word being typed stays text: Backspace in it is Backspace, and the space that ends it makes the pill
        val typing = ed(4, v("see >fix-perf-lag", 17), v("see >fix-perf-la", 16)); assertEquals(false, typing.rewritten); assertEquals(4, typing.live)
        assertNull(ed(4, v("see >fix-perf-lag", 17), v("see >fix-perf-lag ", 18)).live)
        // a word nothing is known of is text: `#5`, an email, a quoted line's `>`
        assertEquals(false, ed(null, v("see #5 and a@b.io", 6), v("see # and a@b.io", 5)).rewritten)
        assertEquals(Triple("> quoted", 1, 1), shown(ed(null, v("> quoted", 0), v("> quoted", 1))))
    }
    @Test fun aPastedWordIsAPillAtOnceAndPlainTextIsLeftAlone() {
        val e = edit(null, v("use ", 4), v("use \$pdf", 8)); assertNull(e.live); assertEquals(Triple("use \$pdf", 8, 8), shown(e))
        val plain = edit(null, v("hello", 5), v("hello!", 6, composing = true)); assertEquals(Triple("hello!", 6, 6), shown(plain)); assertEquals(false, plain.rewritten)
    }
}
