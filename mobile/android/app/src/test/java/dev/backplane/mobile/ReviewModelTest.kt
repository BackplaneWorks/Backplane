package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

// The Diff page's layout functions (the cases of web/test/diff-model.test.ts; the iOS twin: ReviewModelTests.swift), the hub's JSON,
// and what the phone adds: a pick by taps and the page as the rows of one list.
class ReviewModelTest {
    private fun head(h: String, a: List<String> = listOf("stage", "discard")) = ReviewModel.Row(k = 4, t = "@@ -1,4 +1,5 @@ fn main() {", h = h, a = a)
    private fun ctx(o: Int, n: Int, i: Int) = ReviewModel.Row(k = 0, t = "c$o", o = "$o", n = "$n", i = i)
    private fun del(o: Int, i: Int) = ReviewModel.Row(k = 2, t = "d$o", o = "$o", i = i)
    private fun add(n: Int, i: Int) = ReviewModel.Row(k = 1, t = "a$n", n = "$n", i = i)
    private val lines = listOf(
        head("h1"), ctx(1, 1, 0), del(2, 1), del(3, 2), add(2, 3), ctx(4, 3, 4), head("h2", listOf("unstage")), ctx(20, 19, 0), add(20, 1), add(21, 2),
        ReviewModel.Row(k = 3, t = "\\ No newline at end of file", i = 3),
    )
    private fun run(n: Int, from: Int = 1) = (0 until n).map { ctx(from + it, from + it, it) }
    private fun fold(from: Int, to: Int) = ReviewModel.Fold(from, to)

    // ---- two columns from the hub's rows
    @Test fun context_on_both_sides_a_removal_beside_the_addition_that_replaced_it_the_rest_alone() {
        val s = ReviewModel.splitRows(lines)
        assertEquals(
            listOf("=4", "c1|c1", "d2|a2", "d3|·", "c4|c4", "=4", "c20|c20", "·|a20", "·|a21", "=3"),
            s.map { r -> r.full?.let { "=${it.k}" } ?: "${r.left?.t ?: "·"}|${r.right?.t ?: "·"}" },
        )
        assertEquals(2, s[2].li); assertEquals(4, s[2].ri); assertEquals(-1, s[3].ri); assertEquals(-1, s[7].li)
        assertEquals(emptyList<ReviewModel.SplitRow>(), ReviewModel.splitRows(emptyList()))
    }

    // ---- unchanged stretches
    @Test fun a_long_run_keeps_three_lines_at_each_end_none_at_a_header_or_the_files_end_and_never_hides_a_comment() {
        val two = listOf(head("h")) + run(20) + add(21, 20) + run(20, 22)
        assertEquals(listOf(fold(1, 17), fold(25, 41)), ReviewModel.foldContext(two))
        val mid = listOf(head("h"), add(1, 0)) + run(20, 2) + add(22, 21)
        assertEquals(listOf(fold(5, 18)), ReviewModel.foldContext(mid))
        assertEquals(emptyList<ReviewModel.Fold>(), ReviewModel.foldContext(listOf(head("h"), add(1, 0)) + run(9, 2) + add(11, 10)))
        val noted = mid.toMutableList()
        noted[11] = noted[11].copy(c = listOf("k1"))
        assertEquals(listOf(fold(5, 10), fold(12, 18)), ReviewModel.foldContext(noted))
    }

    // ---- what a selection names
    @Test fun a_comments_lines_are_the_new_sides_or_the_old_sides_for_removed_lines_only() {
        assertEquals(ReviewModel.Anchor("new", 1, 2), ReviewModel.commentAnchor(lines, 4, 1))
        assertEquals(ReviewModel.Anchor("old", 2, 3), ReviewModel.commentAnchor(lines, 2, 3))
        assertEquals(ReviewModel.Anchor("new", 20, 21), ReviewModel.commentAnchor(lines, 8, 9))
        assertNull(ReviewModel.commentAnchor(lines, 0, 0))
        assertNull(ReviewModel.commentAnchor(lines, 10, 10))
        assertNull(ReviewModel.commentAnchor(lines, 40, 41))
    }
    @Test fun staging_lines_names_the_hunk_and_the_changed_lines_indices_inside_one_hunk() {
        assertEquals(ReviewModel.Target("h1", listOf("stage", "discard"), listOf(1, 2, 3)), ReviewModel.lineTarget(lines, 1, 4))
        assertEquals(ReviewModel.Target("h2", listOf("unstage"), listOf(2)), ReviewModel.lineTarget(lines, 9, 9))
        assertNull(ReviewModel.lineTarget(lines, 5, 5))
        assertNull(ReviewModel.lineTarget(lines, 4, 8))
        assertNull(ReviewModel.lineTarget(lines, 9, 99))
        assertEquals(6, ReviewModel.hunkOf(lines, 9)); assertEquals(0, ReviewModel.hunkOf(lines, 0))
        assertEquals(-1, ReviewModel.hunkOf(listOf(ctx(1, 1, 0)), 0))
    }

    // ---- words and places
    private fun file(name: String, rows: List<ReviewModel.Row>) = ReviewModel.File(name = name, lines = rows)
    private fun note(id: String, f: String, l: Int, state: String, placed: Boolean) =
        ReviewModel.Comment(id = id, file = f, side = "new", l0 = l, l1 = l, place = "$f:$l", text = "x", by = "person", state = state, placed = placed)
    private val page = ReviewModel.Page(
        held = 1, files = listOf(file("a.rs", lines), file("b.rs", listOf(head("h3")))),
        comments = listOf(note("k1", "a.rs", 1, "held", true), note("k2", "a.rs", 90, "open", false), note("k3", "gone.rs", 1, "open", false)),
    )
    @Test fun the_stops_of_next_and_previous_change_a_headers_parts_a_status_letter() {
        assertEquals(listOf(0 to 0, 0 to 6, 1 to 0), ReviewModel.hunkStops(page.files))
        assertEquals(ReviewModel.Header("@@ -1,4 +1,5 @@", "fn main() {"), ReviewModel.headerParts("@@ -1,4 +1,5 @@ fn main() {"))
        assertEquals(ReviewModel.Header("@@ -1 +1 @@", ""), ReviewModel.headerParts("@@ -1 +1 @@"))
        assertEquals(ReviewModel.Header("no header", ""), ReviewModel.headerParts("no header"))
        assertEquals(ReviewModel.Status("A", "add"), ReviewModel.statusBadge("added"))
        assertEquals(ReviewModel.Status("D", "del"), ReviewModel.statusBadge("deleted"))
        assertEquals("R", ReviewModel.statusBadge("renamed").letter); assertEquals("M", ReviewModel.statusBadge("x").letter)
    }
    @Test fun putting_lines_back_is_called_discard_in_every_scope() {
        assertEquals("Discard", ReviewModel.actLabel("discard")); assertEquals("Discard lines", ReviewModel.actLabel("discard", "lines"))
        assertEquals("Discard file", ReviewModel.actLabel("discard", "file"))
        assertEquals("Stage file", ReviewModel.actLabel("stage", "file")); assertEquals("Unstage", ReviewModel.actLabel("unstage"))
        assertEquals("Stage lines", ReviewModel.actLabel("stage", "lines"))
    }
    @Test fun a_wrapped_lines_rest_sits_under_its_own_indentation_and_two_more() {
        assertEquals(2, ReviewModel.hang("fn main() {")); assertEquals(6, ReviewModel.hang("    let a = 1;"))
        assertEquals(10, ReviewModel.hang("\t\tx")); assertEquals(7, ReviewModel.hang(" \tx"))
        assertEquals(2, ReviewModel.hang("")); assertEquals(6, ReviewModel.hang("    "))
        // a deep line in a narrow column keeps room for its words
        assertEquals(24, ReviewModel.hang(" ".repeat(60) + "x")); assertEquals(10, ReviewModel.hang(" ".repeat(60) + "x", 10))
    }
    @Test fun comments_whose_lines_left_the_diff_are_listed_with_their_file_or_above_the_page() {
        assertEquals(listOf("k2"), ReviewModel.unplaced(page, "a.rs").map { it.id })
        assertEquals(listOf("k3"), ReviewModel.unplaced(page, null).map { it.id })
    }
    @Test fun two_columns_need_the_room() {
        assertEquals("split", ReviewModel.effectiveMode("split", 1200)); assertEquals("unified", ReviewModel.effectiveMode("split", 500))
        assertEquals("split", ReviewModel.effectiveMode("split", 720)); assertEquals("unified", ReviewModel.effectiveMode("unified", 1200))
    }
    @Test fun two_columns_asked_for_on_a_narrow_screen_are_one_and_the_page_says_so() {
        assertEquals(true, ReviewModel.fellBack("split", 411)); assertEquals(false, ReviewModel.fellBack("split", 890))
        assertEquals(false, ReviewModel.fellBack("unified", 411)); assertEquals(false, ReviewModel.fellBack("unified", 890))
    }

    // ---- the phone's own
    @Test fun a_tap_picks_a_line_another_extends_the_pick_the_same_one_lets_go() {
        val one = ReviewModel.pick(null, "a.rs", 4)
        assertEquals(ReviewModel.Sel("a.rs", 4, 4), one)
        val more = ReviewModel.pick(one, "a.rs", 1)
        assertEquals(ReviewModel.Sel("a.rs", 4, 1), more)
        assertEquals(1, more!!.lo); assertEquals(4, more.hi); assertTrue(more.has("a.rs", 2)); assertFalse(more.has("b.rs", 2)); assertFalse(more.has("a.rs", 5))
        assertEquals(ReviewModel.Sel("a.rs", 4, 8), ReviewModel.pick(more, "a.rs", 8))
        assertNull(ReviewModel.pick(one, "a.rs", 4))
        assertEquals(ReviewModel.Sel("b.rs", 0, 0), ReviewModel.pick(more, "b.rs", 0))
        assertEquals(one, ReviewModel.pick(one, "a.rs", -1))
    }
    @Test fun a_place_is_the_file_and_its_line_or_lines() {
        assertEquals("a.rs:12-14", ReviewModel.place("a.rs", ReviewModel.Anchor("new", 12, 14)))
        assertEquals("a.rs:7", ReviewModel.place("a.rs", ReviewModel.Anchor("old", 7, 7)))
    }
    @Test fun there_is_something_to_commit_when_a_file_or_a_count_says_so() {
        assertTrue(ReviewModel.hasChanges(page))
        assertFalse(ReviewModel.hasChanges(ReviewModel.Page()))
        assertTrue(ReviewModel.hasChanges(ReviewModel.Page(scopes = listOf(ReviewModel.Scope("thread", "Thread", null), ReviewModel.Scope("unstaged", "Unstaged", 2)))))
    }
    private fun names(items: List<ReviewModel.Item>) = items.map {
        when (it) {
            is ReviewModel.Item.StrayHead -> "stray"
            is ReviewModel.Item.Card -> (if (it.outdated) "old:" else "card:") + it.id
            is ReviewModel.Item.FileHead -> "file${it.fi}" + if (it.open) "" else "-"
            is ReviewModel.Item.Note -> "note:${it.what}"
            is ReviewModel.Item.Hunk -> "h${it.ri}"
            is ReviewModel.Item.Line -> "${it.ri}"
            is ReviewModel.Item.Two -> "${it.li}|${it.ri}"
            is ReviewModel.Item.Folded -> "fold${it.from}-${it.to}"
            is ReviewModel.Item.More -> "more${it.n}"
        }
    }
    @Test fun the_page_as_one_list_in_one_column_and_in_two() {
        val rows = lines.toMutableList(); rows[4] = rows[4].copy(c = listOf("k1", "nobody"))
        val p = page.copy(files = listOf(file("a.rs", rows), file("b.rs", listOf(head("h3"))), ReviewModel.File(name = "c.bin", binary = true), ReviewModel.File(name = "d.rs", status = "renamed")), more = 3)
        val one = ReviewModel.layout(p, false, emptySet(), emptySet())
        assertEquals(
            listOf("stray", "old:k3", "file0", "old:k2", "h0", "1", "2", "3", "4", "card:k1", "5", "h6", "7", "8", "9", "10", "file1", "h0", "file2", "note:binary", "file3", "note:renamed", "more3"),
            names(one),
        )
        assertEquals(one.size, one.map { it.key }.toSet().size)
        val two = ReviewModel.layout(p, true, setOf("b.rs", "c.bin", "d.rs"), emptySet())
        assertEquals(listOf("stray", "old:k3", "file0", "old:k2", "h0", "1|1", "2|4", "card:k1", "3|-1", "5|5", "h6", "7|7", "-1|8", "-1|9", "10", "file1-", "file2-", "file3-", "more3"), names(two))
        assertEquals(two.size, two.map { it.key }.toSet().size)
    }
    @Test fun unchanged_stretches_are_one_row_until_opened() {
        val rows = listOf(head("h"), add(1, 0)) + run(20, 2) + add(22, 21)
        val p = ReviewModel.Page(files = listOf(file("a.rs", rows)))
        assertEquals(listOf("file0", "h0", "1", "2", "3", "4", "fold5-18", "19", "20", "21", "22"), names(ReviewModel.layout(p, false, emptySet(), emptySet())))
        assertEquals(listOf("file0", "h0", "-1|1", "2|2", "3|3", "4|4", "fold5-18", "19|19", "20|20", "21|21", "-1|22"), names(ReviewModel.layout(p, true, emptySet(), emptySet())))
        assertEquals(24, ReviewModel.layout(p, false, emptySet(), setOf("a.rs:5")).size)
    }

    // ---- the hub's JSON
    @Test fun the_hubs_page_is_read_field_by_field_and_a_missing_field_is_its_empty_value() {
        val p = ReviewModel.page(JSONObject("""{"summary":"1 file, +2 −1","scope":"unstaged","scopes":[{"id":"thread","label":"Thread","n":null},{"id":"unstaged","label":"Unstaged","n":2}],
            "context":10,"held":1,"open":2,"undo":"Discard in a.rs","more":4,"rev":2,
            "files":[{"name":"src/a.rs","from":"src/b.rs","status":"renamed","add":2,"del":1,"binary":false,"acts":["stage","discard"],"st":"some","lines":[
              {"k":4,"t":"@@ -1,2 +1,3 @@ fn a()","o":"","n":"","h":"abc","a":["stage"],"st":"some"},
              {"k":1,"t":"let x = 1;","o":"","n":"2","i":1,"g":[[1,"let"],[0," x = "],[12,"1"],[0,";"]],"s":true,"c":["k1"]}]}],
            "comments":[{"id":"k1","file":"src/a.rs","side":"new","l0":2,"l1":2,"place":"src/a.rs:2","text":"why?","by":"person","at":1700000000,"state":"open","placed":true,"hunk":"abc","snip":"+let x = 1;",
              "replies":[{"id":"r1","text":"because","by":"agent","at":1700000100}]}]}"""))
        assertEquals("unstaged", p.scope); assertEquals(10, p.context); assertEquals(1, p.held); assertEquals(2, p.open); assertEquals("Discard in a.rs", p.undo); assertEquals(4, p.more)
        assertEquals(listOf(ReviewModel.Scope("thread", "Thread", null), ReviewModel.Scope("unstaged", "Unstaged", 2)), p.scopes)
        val f = p.files.single()
        assertEquals("src/a.rs", f.name); assertEquals("src/b.rs", f.from); assertEquals("renamed", f.status); assertEquals(listOf("stage", "discard"), f.acts); assertEquals("some", f.st)
        val (h, l) = f.lines
        assertEquals(4, h.k); assertEquals("abc", h.h); assertEquals(listOf("stage"), h.a); assertEquals("some", h.st); assertNull(h.i)
        assertEquals(1, l.i); assertTrue(l.s); assertEquals(listOf("k1"), l.c); assertEquals("2", l.n); assertEquals("", l.o)
        assertEquals(listOf(ReviewModel.Run(1, "let"), ReviewModel.Run(0, " x = "), ReviewModel.Run(12, "1"), ReviewModel.Run(0, ";")), l.g)
        assertEquals(l.t, l.g.joinToString("") { it.text })
        val c = p.comments.single()
        assertEquals("open", c.state); assertTrue(c.placed); assertEquals(1700000000L, c.at); assertEquals("agent", c.replies.single().by)
        val bare = ReviewModel.page(JSONObject("{}"))
        assertEquals(ReviewModel.Page(), bare)
        assertEquals(ReviewModel.File(name = "x", status = ""), ReviewModel.file(JSONObject("""{"name":"x"}""")))
    }

    // the person's code review is a note the hub marks as a card (data/1 `card`); an older hub sends none and the note is the line it was
    @Test fun aSentCodeReviewIsACard() {
        val e = parseEntry(org.json.JSONObject("""{"id":"m4","kind":"note","label":"Code review · 1 comment on 1 file","tone":"info","text":"1. `bench/src/panel.ts:6`\n\n   ```diff\n   @@ -4,3 +4,4 @@\n   +const x = 1\n   ```\n\n   **why** `x`?","at":7,"card":"review"}"""))
        assertEquals("review", e.card)
        assertEquals("Code review" to "1 comment on 1 file", reviewCardHead(e.label))
        assertEquals("Code review" to "", reviewCardHead("Code review"))
        assertEquals("", parseEntry(org.json.JSONObject("""{"id":"n","kind":"note","label":"Code review · 1 comment on 1 file","text":"a"}""")).card)
        assertEquals("", parseEntry(org.json.JSONObject("""{"id":"n","kind":"note","text":"a","card":null}""")).card)
        assertEquals("review", parseEntry(SnapshotCache.entryToJson(e)).card)
    }

    @Test fun anEditorOpensAtTheFirstChangedLine() {
        val ctx = ReviewModel.Row(k = 0, t = " a", o = "7", n = "7")
        assertEquals(9, ReviewModel.firstChanged(listOf(ctx, ReviewModel.Row(k = 2, t = "-b", o = "8"), ReviewModel.Row(k = 1, t = "+c", n = "9"))))
        assertEquals(8, ReviewModel.firstChanged(listOf(ctx, ReviewModel.Row(k = 2, t = "-b", o = "8"))))
        assertEquals(1, ReviewModel.firstChanged(listOf(ctx)))
    }
}
