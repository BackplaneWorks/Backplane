package dev.backplane.mobile

import org.junit.Assert.assertEquals
import org.junit.Test

class DataFoldTest {
    private fun tool(id: String, name: String = "Bash", text: String = "ls") = DEntry(id, "tool", text, 1, tool = DTool(name, text, "done"))

    private fun thought(id: String, text: String = "Checking") = DEntry(id, "note", text, 1, tone = "thinking", folds = true)

    @Test fun streamingActivityAcrossInternalTurnsKeepsOneStableDrawer() {
        val mixed = listOf(thought("a"), tool("b"), thought("c"), tool("d"),
            DEntry("blank", "assistant", " ", 4), DEntry("hidden", "user", "resume", 5, agentOnly = true),
            thought("e"), tool("f"))
        for (n in 1..mixed.size) {
            val row = DataFold.rows(mixed.take(n), true).single() as DRow.Fold
            assertEquals("fold:a", row.id)
            assertEquals(true, row.fold.live)
        }
        val fold = (DataFold.rows(mixed, false).single() as DRow.Fold).fold
        assertEquals(listOf("a", "b", "c", "d", "e", "f"), fold.items.map { it.id })
        assertEquals("thinking · 3 tool calls · Bash", fold.label)
    }

    @Test fun repliesUsersErrorsAndApprovalCardsSeparateDrawers() {
        val ask = DAsk("q", "open", "Allow?", emptyList(), null, kind = "approval")
        for (boundary in listOf(DEntry("v", "assistant", "[Report](https://example.com)", 2),
            DEntry("v", "user", "go", 2), DEntry("v", "ask", "", 2, ask = ask),
            DEntry("v", "note", "Failure", 2, tone = "error"))) {
            val rows = DataFold.rows(listOf(thought("a"), tool("b"), boundary, thought("c")), false)
            assertEquals(listOf("fold:a", "v", "fold:c"), rows.map { it.id })
        }
    }

    @Test fun aRunEndsAtAMessageAndOnlyTheLastOfARunningTurnIsLive() {
        val rows = DataFold.rows(listOf(tool("1"), tool("2"), DEntry("u", "user", "x", 1), tool("3")), true)
        assertEquals(listOf("fold:1", "u", "fold:3"), rows.map { it.id })
        assertEquals(false, (rows[0] as DRow.Fold).fold.live)
        assertEquals(true, (rows[2] as DRow.Fold).fold.live)
        assertEquals(false, (DataFold.rows(listOf(tool("1")), false)[0] as DRow.Fold).fold.live)
    }

    // Older calls join the front of the run the reader is on: its list key must not change, or the list loses its place mid-fling.
    @Test fun aRunKeepsTheKeyItWasShownUnderWhenOlderCallsJoinIt() {
        val shown = HashSet<String>()
        val first = DataFold.rows(listOf(tool("3"), tool("4"), DEntry("u", "user", "x", 1), tool("5")), false)
        assertEquals(listOf("f:3", "e:u", "f:5"), DataFold.keys(first, shown))
        val grown = DataFold.rows(listOf(DEntry("a", "user", "x", 1), tool("1"), tool("2"), tool("3"), tool("4"), DEntry("u", "user", "x", 1), tool("5")), false)
        assertEquals(listOf("a", "fold:1", "u", "fold:5"), grown.map { it.id })
        val keys = DataFold.keys(grown, shown)
        assertEquals(listOf("e:a", "f:3", "e:u", "f:5"), keys)
        assertEquals(keys.size, keys.toSet().size)
        assertEquals("the same again on the next pass", keys, DataFold.keys(grown, shown))
    }

    @Test fun anEntryNamedLikeARunHasItsOwnKey() {
        val shown = hashSetOf("3")
        val keys = DataFold.keys(DataFold.rows(listOf(DEntry("fold:3", "user", "x", 1), DEntry("f:3", "user", "x", 1), tool("1"), tool("3")), false), shown)
        assertEquals(listOf("e:fold:3", "e:f:3", "f:3"), keys)
    }

    @Test fun anOpenedRunIsNotJoinedByOlderCalls() {
        val rows = DataFold.rows(listOf(tool("1"), tool("2"), tool("3"), tool("4")), false, split = setOf("3"))
        assertEquals(listOf("fold:1", "fold:3"), rows.map { it.id })
        assertEquals(listOf("3", "4"), (rows[1] as DRow.Fold).fold.items.map { it.id })
        assertEquals("opened from its first entry it stays whole", 1, DataFold.rows(listOf(tool("3"), tool("4")), false, split = setOf("3")).size)
    }

    @Test fun liveShellFoldLabelUsesFirstNonEmptyCommandLine() {
        val label = DataFold.label(listOf(tool("1", name = "shell", text = "\n  cargo test --offline\n  echo done")), true)
        assertEquals("1 tool call · running: cargo test --offline", label)
    }
}
