package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

// native/host/src/term/vt/tests.rs, case for case (same names, same expected strings): the phone's emulator is the hub's.
class VtTest {
    private val E = "\u001b"
    private fun feed(v: Vt, s: String): Vt { v.feed(s); return v }
    private fun run(c: Int, r: Int, s: String) = feed(Vt(c, r), s)
    private fun text(l: VLine) = l.runs.joinToString("") { it.text }
    private fun screen(v: Vt) = v.lines(0).joinToString("|") { text(it) }
    private fun scrolled(v: Vt, n: Int) = v.lines(n).joinToString("|") { text(it) }
    private fun cur(v: Vt) = v.cursor().let { "${it.x},${it.y}${if (it.visible) 1 else 0}" }
    private fun bytes(b: ByteArray) = b.joinToString("") { val x = it.toInt() and 255; if (x == 27) "^[" else if (x < 32 || x >= 127) "<$x>" else x.toChar().toString() }
    private fun eq(name: String, got: String, want: String) = assertEquals(name, want, got)

    @Test fun vt_cursor_and_erase() {
        eq("vt cup", screen(run(5, 3, "$E[2;3HX")), "|  X|")
        eq("vt cursor moves", screen(run(6, 3, "$E[3;3H$E[AU$E[2DL$E[BD$E[CR")), "| LU|  D R")
        eq("vt cha vpa", screen(run(6, 3, "$E[4GA$E[3dB")), "   A||    B")
        eq("vt cursor clamps", cur(run(5, 3, "$E[99;99H")), "4,21")
        eq("vt el 0", screen(run(10, 1, "abcdef$E[1;3H$E[K")), "ab")
        eq("vt el 1", screen(run(10, 1, "abcdef$E[1;3H$E[1K")), "   def")
        eq("vt el 2", screen(run(10, 1, "abcdef$E[2K")), "")
        eq("vt ed 0", screen(run(5, 3, "aaa\r\nbbb\r\nccc$E[2;2H$E[J")), "aaa|b|")
        eq("vt ed 1", screen(run(5, 3, "aaa\r\nbbb\r\nccc$E[2;2H$E[1J")), "|  b|ccc")
        eq("vt ed 2", screen(run(5, 3, "aaa\r\nbbb$E[2J")), "||")
        eq("vt ich", screen(run(10, 1, "abcdef\r$E[2@")), "  abcdef")
        eq("vt dch", screen(run(10, 1, "abcdef\r$E[2P")), "cdef")
        eq("vt ech", screen(run(10, 1, "abcdef\r$E[2X")), "  cdef")
        eq("vt il", screen(run(5, 3, "a\r\nb\r\nc$E[2;1H$E[L")), "a||b")
        eq("vt dl", screen(run(5, 3, "a\r\nb\r\nc$E[1;1H$E[M")), "b|c|")
        eq("vt scroll", screen(run(5, 3, "1\r\n2\r\n3\r\n4")), "2|3|4")
        eq("vt ri", screen(run(5, 3, "1\r\n2$E[H${E}M0")), "0|1|2")
    }
    @Test fun vt_regions_and_screens() {
        val rs = run(10, 5, "a\r\nb\r\nc\r\nd\r\ne$E[2;4r$E[4;1H\n\nX"); eq("vt scroll region", screen(rs), "a|d||X|e")
        eq("vt su", screen(run(5, 3, "1\r\n2\r\n3$E[S")), "2|3|"); eq("vt sd", screen(run(5, 3, "1\r\n2\r\n3$E[T")), "|1|2")
        val top = run(5, 4, "$E[1;3ra\r\nb\r\nc\r\nd"); eq("vt region at top", screen(top), "b|c|d|"); eq("vt region at top history", top.history().toString(), "1")
        eq("vt origin mode", screen(run(5, 4, "$E[2;3r$E[?6h$E[1;1HX")), "|X||")
        eq("vt cnl", screen(run(5, 2, "ab$E[Ec")), "ab|c")
        eq("vt alt 47", screen(run(5, 1, "m$E[?47hx$E[?47l")), "m")
        eq("vt da2", bytes(run(10, 1, "$E[>c").replies()), "^[[>1;10;0c")
        val alt1 = run(10, 3, "main$E[?1049h$E[2;2Halt"); val alt2 = feed(run(10, 3, "main$E[?1049h$E[2;2Halt"), "$E[?1049l")
        eq("vt alt screen", screen(alt1), "| alt|"); eq("vt alt restore", screen(alt2), "main||"); eq("vt alt cursor", cur(alt2), "4,01"); assertTrue(alt1.alt())
    }
    @Test fun vt_text_encodings_and_replies() {
        val split = Vt(10, 2); split.feed(byteArrayOf(97, 226.toByte(), 156.toByte())); split.feed(byteArrayOf(147.toByte(), 98)); eq("vt utf8 split", screen(split), "a✓b|")
        val bad = Vt(5, 1); bad.feed(byteArrayOf(97, 255.toByte(), 98)); eq("vt utf8 bad", screen(bad), "a�b")
        eq("vt wide", cur(run(10, 1, "中a")), "3,01"); eq("vt wide text", screen(run(10, 1, "中a")), "中a")
        eq("vt dec graphics", screen(run(10, 1, "$E(0lqk$E(Bq")), "┌─┐q")
        val dsr = run(10, 5, "$E[3;4H$E[6n"); eq("vt dsr", bytes(dsr.replies()), "^[[3;4R"); dsr.drain(); eq("vt drain", bytes(dsr.replies()), "")
        eq("vt da", bytes(run(10, 1, "$E[c").replies()), "^[[?1;2c")
        eq("vt title bel", run(10, 1, "$E]0;hello\u0007x").title(), "hello")
        eq("vt title st", run(10, 1, "$E]2;wörld$E\\x").title(), "wörld")
        eq("vt title text", screen(run(10, 1, "$E]2;t$E\\x")), "x")
        eq("vt osc split", feed(run(10, 1, "$E]0;ab"), "c\u0007").title(), "abc")
        eq("vt unknown csi", screen(run(10, 1, "a$E[?1000;1006h$E[>4;1m$E[5 qb")), "ab")
        eq("vt dcs skipped", screen(run(10, 1, "a${E}P+q544e$E\\b")), "ab")
        eq("vt cursor hide", cur(run(10, 1, "$E[?25l")), "0,00")
        eq("vt save restore", cur(run(10, 3, "$E[2;5H${E}7$E[H${E}8")), "4,11")
        eq("vt reset", screen(run(10, 2, "abc${E}c")), "|")
    }
    @Test fun vt_scrollback_and_resize() {
        val sb = run(6, 3, "1\r\n2\r\n3\r\n4\r\n5")
        eq("vt scrollback", scrolled(sb, 1), "2|3|4"); eq("vt scrollback all", scrolled(sb, 9), "1|2|3"); eq("vt history", sb.history().toString(), "2")
        var v = run(10, 2, "abcdefgh"); v.resize(4, 2); eq("vt resize narrow", screen(v), "abcd|")
        v = run(4, 3, "a\r\nb\r\nc"); v.resize(4, 2); eq("vt resize short", screen(v), "b|c"); eq("vt resize short history", scrolled(v, 1), "a|b")
        v = run(4, 2, "ab"); v.resize(6, 3); eq("vt resize grow", screen(v), "ab||")
    }
    @Test fun vt_keys_and_paste() {
        val plain = Vt(10, 2); val app = run(10, 2, "$E[?1h$E[?2004h")
        fun k(v: Vt, ks: Int, t: Int, m: Int) = bytes(v.key(ks, t, m))
        eq("vt key kp enter", k(plain, 65421, 13, 0), "<13>"); eq("vt key return", k(plain, 65293, 13, 0), "<13>"); eq("vt key backspace", k(plain, 65288, 8, 0), "<127>")
        eq("vt key up", k(plain, 65362, 0, 0), "^[[A"); eq("vt key up app", k(app, 65362, 0, 0), "^[OA"); eq("vt key shift up", k(plain, 65362, 0, 1), "^[[1;2A")
        eq("vt key ctrl right", k(plain, 65363, 0, 4), "^[[1;5C"); eq("vt key ctrl c", k(plain, 99, 99, 4), "<3>"); eq("vt key ctrl c text", k(plain, 99, 3, 4), "<3>")
        eq("vt key alt x", k(plain, 120, 120, 8), "^[x"); eq("vt key text", k(plain, 233, 233, 0), "<195><169>")
        eq("vt key f1", k(plain, 65470, 0, 0), "^[OP"); eq("vt key f5", k(plain, 65474, 0, 0), "^[[15~"); eq("vt key delete", k(plain, 65535, 0, 0), "^[[3~")
        eq("vt key pgup ctrl", k(plain, 65365, 0, 4), "^[[5;5~"); eq("vt key backtab", k(plain, 65056, 0, 1), "^[[Z"); eq("vt key tab", k(plain, 65289, 9, 0), "<9>")
        eq("vt key escape", k(plain, 65307, 27, 0), "^["); eq("vt key shift", k(plain, 65505, 0, 1), "")
        eq("vt paste", bytes(plain.paste("a\nb\r\nc")), "a<13>b<13>c"); eq("vt paste bracketed", bytes(app.paste("x\u001by")), "^[[200~xy^[[201~")
    }
    @Test fun bounded() {
        val v = Vt(100000, 100000); assertTrue(v.cols() <= VT_MAX_COLS && v.rows() <= VT_MAX_ROWS)
        repeat(5000) { v.feed("line\r\n") }; assertTrue(v.history() <= VT_SCROLLBACK)
        v.feed("$E]0;${"x".repeat(100000)}\u0007"); assertTrue(v.title().length <= 4096)
        repeat(5000) { v.feed("$E[6n") }; assertTrue(v.replies().size <= 4096)
    }
    /** Recorded from a pty: `ls --color -la`, `grep --color -n` and two lines of a coloured flood (256 and true colour, wide characters). */
    private val flood = ("drwxrwxr-x 3 1000 4096 12 \u001b[0m\u001b[01;34m.\u001b[0m\r\n" +
        "drwxrwxr-x 4 1000 4096 12 \u001b[01;34m..\u001b[0m\r\n" +
        "-rw-rw-r-- 1 1000    8 12 \u001b[01;31ma.tar\u001b[0m\r\n" +
        "-rwxr-xr-x 1 1000    8 12 \u001b[01;32mrun.sh\u001b[0m\r\n" +
        "drwxrwxr-x 2 1000 4096 12 \u001b[01;34msrc\u001b[0m\r\n" +
        "\u001b[35m\u001b[Knotes.txt\u001b[m\u001b[K\u001b[36m\u001b[K:\u001b[m\u001b[K\u001b[32m\u001b[K1\u001b[m\u001b[K\u001b[36m\u001b[K:\u001b[m\u001b[Kred \u001b[01;31m\u001b[Kfox\u001b[m\u001b[K\r\n" +
        "\u001b[35m\u001b[Krun.sh\u001b[m\u001b[K\u001b[36m\u001b[K:\u001b[m\u001b[K\u001b[32m\u001b[K1\u001b[m\u001b[K\u001b[36m\u001b[K:\u001b[m\u001b[Kred \u001b[01;31m\u001b[Kfox\u001b[m\u001b[K\r\n" +
        "\u001b[31m000000000\u001b[0m \u001b[4;38;5;197muickbro\u001b[0m \u001b[1;38;5;60mickbr\u001b[0m \u001b[4;38;5;70mckbrow\u001b[0m \u001b[1;38;5;39mickbrown\u001b[0m \u001b[48;5;20m | \u001b[0m \u001b[38;2;95;135;0mcafé\u001b[0m │ 漢字\r\n" +
        "\u001b[32m000000001\u001b[0m \u001b[4;38;5;56muickbr\u001b[0m \u001b[48;5;21m | \u001b[0m \u001b[38;2;95;135;1mcafé\u001b[0m │ 漢字\r\n").toByteArray(Charsets.UTF_8)
    /** Output cut anywhere, right after an ESC too, then the tty's echo of Ctrl-C or Ctrl-Z and a prompt with no colours: the prompt is on the screen. */
    @Test fun a_prompt_after_ctrl_c_shows_wherever_the_output_was_cut() {
        for (cut in 0..flood.size) for (echo in listOf("^C\r\n", "^C\n\r", "^Z\r\n[1]+  Stopped                 sh gen\r\n")) {
            val v = Vt(100, 6); v.feed(flood.copyOfRange(0, cut)); v.feed(echo); v.feed("\$ echo hello\r\nhello\r\n\$ ")
            val y = v.cursor().y; eq("cut at $cut, $echo", (0..2).joinToString("|") { if (y < it) "" else text(v.lines(0)[y - it]).trimEnd() }, "\$|hello|\$ echo hello")
        }
        eq("a colour ends it", screen(run(20, 2, "a\u001b^C\u001b[31mred")), "ared|")
    }
    @Test fun strings_and_what_ends_them() {
        for ((s, want) in listOf("A^B" to "A^B|",
            "A\u001b^B" to "A|",
            "A\u001b^x\u001b[0mB" to "AB|",
            "A\u001b^x\r\nB" to "A|B",
            "A\u001b^x\u0007B" to "A|",
            "A\u001b^x\u0018B" to "AB|",
            "A\u001b^x\u001aB" to "AB|",
            "A\u001b^x\u001b\\B" to "AB|",
            "A\u001b^x\u001bcB" to "B|",
            "A\u001b_B" to "A|",
            "A\u001bXB" to "A|",
            "A\u001bPB" to "A|",
            "A\u001b\u001b[0mB" to "AB|",
            "A\u001b[3^CB" to "ACB|",
            "A\u001b_x\u001b[0mB" to "A|",
            "A\u001bXx\r\nB" to "A|",
            "A\u001bPx\u001b[0m\r\nB" to "A|")) eq(s, screen(run(10, 2, s)), want)
    }
    /** A string that is ended stays hidden, however the bytes are cut into reads. */
    @Test fun an_ended_string_is_never_drawn() {
        for ((name, s) in listOf("kitty" to "\u001b_Ga=T,f=100,m=1;iVBORw0KGgoAAAANSUhEUg\r\nAAAAUA\u001b\\\u001b_Gm=0;AAAFCAYAAACNbyblAAAA\u001b\\",
            "sixel" to "\u001bP0;0;8q\"1;1;12;12#0;2;0;0;0#1;2;100;0;0\r\n#1!12~-\r\n#1!12~-\u001b\\",
            "tmux" to "\u001bPtmux;\u001b\u001b]2;inner\u0007\u001b\u001b[31mred\r\ntext\u001b\\",
            "decrqss" to "\u001bP\$qm\u001b\\\u001bP+q544e\u001b\\",
            "pm" to "\u001b^a message\u001b\\",
            "sos" to "\u001bXa\r\nb\u001b\\",
            "apc" to "\u001b_title\u001b\\")) {
            val b = "A${s}B".toByteArray(Charsets.UTF_8)
            for (cut in 0..b.size) {
                val v = Vt(20, 3); v.feed(b.copyOfRange(0, cut)); v.feed(b.copyOfRange(cut, b.size))
                eq("$name cut at $cut", "${screen(v)} ${v.title()} ${v.replies().size} ${cur(v)}", "AB||  0 2,01")
            }
        }
    }

    /** The hub's own snapshots (test/mobile/term_snapshot_cases.json, written by native/host/src/term/tests.rs): the screen, the cursor and the older lines, none twice. */
    @Test fun everySnapshotOfTheHubGivesItsScreenAndItsOlderLinesOnce() {
        val file = "test/mobile/term_snapshot_cases.json"; var dir = File("").absoluteFile; while (!File(dir, file).exists()) dir = dir.parentFile!!
        val cases = JSONArray(File(dir, file).readText()); assertTrue(cases.length() >= 12)
        fun look(l: VLine) = l.runs.joinToString("") { "[${it.text} ${it.fg} ${it.bg} ${(if (it.bold) 1 else 0) + (if (it.underline) 2 else 0)}]" }
        fun <T> JSONArray.all(f: (Any) -> T) = List(length()) { f(get(it)) }
        fun looks(a: JSONArray) = a.all { row -> (row as JSONArray).all { r -> (r as JSONArray).let { "[${it.getString(0)} ${it.getInt(1)} ${it.getInt(2)} ${it.getInt(3)}]" } }.joinToString("") }.joinToString("\n")
        for (c in cases.all { it as JSONObject }) { var v = Vt(80, 24); for (step in c.getJSONArray("steps").all { it as JSONObject }) {
            for (f in step.getJSONArray("frames").all { it as JSONObject }) {
                f.optJSONArray("reset")?.let { v = Vt(it.getInt(0), it.getInt(1)) }
                v.feed(java.util.Base64.getDecoder().decode(f.getString("b")))
            }
            val want = step.getJSONObject("want"); val name = "${c.getString("name")} / ${step.getString("after")}"; val at = want.getJSONArray("cursor"); val size = want.getJSONArray("size")
            eq(name, "${v.cols()}x${v.rows()} ${v.alt()}", "${size.getInt(0)}x${size.getInt(1)} ${want.getBoolean("alt")}"); eq(name, cur(v), "${at.getInt(0)},${at.getInt(1)}${at.getInt(2)}")
            eq(name, v.lines(0).joinToString("\n") { look(it) }, looks(want.getJSONArray("screen")))
            val older = (v.history() downTo 1).map { v.lines(it)[0] }
            eq(name, older.joinToString("\n") { text(it) }, want.getJSONArray("older").all { it as String }.joinToString("\n"))
            want.optJSONArray("olderLook")?.let { eq(name, older.joinToString("\n") { l -> look(l) }, looks(it)) }
        } }
    }
}
