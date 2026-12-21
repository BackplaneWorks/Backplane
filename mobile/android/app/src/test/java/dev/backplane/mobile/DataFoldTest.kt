package dev.backplane.mobile

import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.File

class DataFoldTest {
    private fun tool(id: String, name: String = "Bash", text: String = "ls") = DEntry(id, "tool", text, 1, tool = DTool(name, text, "done"))

    private fun thought(id: String, text: String = "Checking") = DEntry(id, "note", text, 1, tone = "thinking", folds = true)

    @Test fun bottomCollapseOnlyForLongContentAndClosesOnlyItsOwnRun() {
        val four = (1..4).map { tool(it.toString()) }
        assertEquals(false, DataFold.needsCollapse(four))
        assertEquals(true, DataFold.needsCollapse(four + thought("5")))
        assertEquals(false, DataFold.needsCollapse(listOf(thought("6", "x".repeat(500)))))
        assertEquals(7, DataFold.detailLines("x".repeat(448)))
        assertEquals(8, DataFold.detailLines("x".repeat(449)))
        assertEquals(8, DataFold.detailLines("a\nb\nc\nd\ne\nf\ng\nh"))
        val open = setOf("1", "thought:1", "other")
        assertEquals(setOf("thought:1", "other"), DataFold.toggle(open, "1"))
    }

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

    @Test fun partialRepliesStayHiddenAndLeaveTheLastToolRunning() {
        val rows = DataFold.rows(listOf(
            DEntry("live:t:42:stopped", "assistant", "Stopped", 1),
            tool("1"),
            DEntry("live:t.1", "assistant", "Cached", 2),
            DEntry("tmp", "assistant", "Writing", 3, live = true)
        ), true)
        assertEquals(listOf("live:t:42:stopped", "fold:1"), rows.map { it.id })
        assertEquals(true, (rows.last() as DRow.Fold).fold.live)
    }

    @Test fun labelsAreTheHubs() {
        var f = File("").absoluteFile
        while (!File(f, "test/mobile/fold_labels.json").exists()) f = f.parentFile
        val cases = JSONArray(File(f, "test/mobile/fold_labels.json").readText())
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i); val rows = c.getJSONArray("rows")
            val run = (0 until rows.length()).map { n ->
                val r = rows.getJSONObject(n)
                when {
                    r.optBoolean("thought") -> thought("a$n", r.getString("text"))
                    r.optBoolean("step") -> DEntry("a$n", "step", r.getString("text"), 1)
                    else -> tool("a$n", r.getString("name"), r.getString("text"))
                }
            }
            assertEquals(c.getString("label"), DataFold.label(run, c.getBoolean("live")))
        }
    }

    @Test fun aRunEndsAtAMessageAndOnlyTheLastOfARunningTurnIsLive() {
        val rows = DataFold.rows(listOf(tool("1"), tool("2"), DEntry("u", "user", "x", 1), tool("3")), true)
        assertEquals(listOf("fold:1", "u", "fold:3"), rows.map { it.id })
        assertEquals(false, (rows[0] as DRow.Fold).fold.live)
        assertEquals(true, (rows[2] as DRow.Fold).fold.live)
        assertEquals(false, (DataFold.rows(listOf(tool("1")), false)[0] as DRow.Fold).fold.live)
    }

    // #1325: a shut thought's line, the desktop's screens/thought.rs `head_line`, from the table both are held to
    @Test fun aThoughtShutShowsItsFirstLine() {
        var f = File("").absoluteFile
        while (!File(f, "test/mobile/thought_lines.json").exists()) f = f.parentFile
        val cases = JSONArray(File(f, "test/mobile/thought_lines.json").readText())
        for (i in 0 until cases.length()) { val c = cases.getJSONObject(i); assertEquals(c.getString("line"), DataFold.thoughtLine(c.getString("text"))) }
        assertEquals(true, parseEntry(org.json.JSONObject("""{"id":"t","kind":"note","text":"a","tone":"thinking","folds":true}""")).folds)
        assertEquals(false, parseEntry(org.json.JSONObject("""{"id":"n","kind":"note","text":"a"}""")).folds)
    }
}
