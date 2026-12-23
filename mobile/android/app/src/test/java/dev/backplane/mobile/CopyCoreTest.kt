package dev.backplane.mobile

import org.junit.Assert.*
import org.junit.Test

// Copyable's pure part: the port of native/host/src/md/copy.rs (its tests, case for case), what gets a button when the hub says and when it does not,
// and Run in terminal's bytes and wait (the desktop's screens/term.rs tests).
class CopyCoreTest {

    @Test fun the_hubs_answer_wins_and_the_rules_serve_an_older_hub() {
        val hub = CopyLookup.of(listOf(CopyPiece("git status", true), CopyPiece("make\nmake install", true)), hubHasCopy = true)
        assertEquals(CopyPiece("git status", true), hub.inline("git status"))
        assertNull("the hub did not name it: no button, whatever the rules say", hub.inline("3552c7cfd"))
        assertTrue(hub.blockCmd("make\nmake install\n", ""))
        assertFalse("every block copies; Run only when the hub says it is a command", hub.blockCmd("cargo test", "sh"))
        // a reply with no `copy` from a hub that sends it: nothing inline; one still arriving (live) has no answer yet, so the rules
        assertNull(CopyLookup.of(null, hubHasCopy = true).inline("git status"))
        assertEquals(CopyPiece("git status", true), CopyLookup.of(null, hubHasCopy = true, live = true).inline("git status"))
        // a hub without the feature: the rules
        val old = CopyLookup.of(null, hubHasCopy = false)
        assertEquals(CopyPiece("3552c7cfd", false), old.inline("3552c7cfd")); assertNull(old.inline("foo()"))
        assertTrue(old.blockCmd("cargo test", "sh")); assertFalse(old.blockCmd("fn main() {}", "rust"))
        assertEquals(listOf(CopyPiece("git status", true)), old.pieces("run `git status` now"))
        assertNotEquals(hub.key, old.key)
    }

    @Test fun parse_copy_says_absent_and_empty_apart() {
        assertNull(parseCopy(null))
        assertEquals(emptyList<CopyPiece>(), parseCopy(org.json.JSONArray()))
        val a = org.json.JSONArray("""[{"text":"git status","cmd":true},{"text":"/a/b"}]""")
        assertEquals(listOf(CopyPiece("git status", true), CopyPiece("/a/b", false)), parseCopy(a))
        assertEquals(parseCopy(a), parseCopy(copyJson(parseCopy(a)!!)))
    }

    @Test fun run_in_terminal_types_the_command_and_never_enter() {
        val plain = Vt(80, 24)
        assertArrayEquals("sudo apt-get install -y x".toByteArray(), RunInTerminal.prefillBytes("sudo apt-get install -y x\n", plain))
        // no bracketed paste: one line, so nothing runs before the person's Enter
        assertArrayEquals("cd a    && make && make install".toByteArray(), RunInTerminal.prefillBytes("cd a \\\n  && make\n# done\nmake install", plain))
        val b = Vt(80, 24); b.feed("\u001b[?2004h$ ".toByteArray())
        val got = RunInTerminal.prefillBytes("make\nmake install", b)
        assertArrayEquals("\u001b[200~make\rmake install\u001b[201~".toByteArray(), got)
        assertNotEquals('\r'.code.toByte(), got.last())
        assertFalse(RunInTerminal.prefillBytes("a\u001bb\nc", plain).contains(0x1b))
    }

    @Test fun run_in_terminal_waits_for_the_prompt_and_not_into_a_full_screen_program() {
        val v = Vt(80, 24)
        assertEquals(false, RunInTerminal.ready(v, 0))
        assertEquals(true, RunInTerminal.ready(v, RunInTerminal.WAIT_MS * 4))
        v.feed("$ ".toByteArray()); assertEquals(false, RunInTerminal.ready(v, 0)); assertEquals(true, RunInTerminal.ready(v, RunInTerminal.WAIT_MS))
        v.feed("\u001b[?2004h".toByteArray()); assertEquals(true, RunInTerminal.ready(v, 0))
        v.feed("\u001b[?1049h".toByteArray()); assertNull(RunInTerminal.ready(v, RunInTerminal.WAIT_MS))
    }
}
