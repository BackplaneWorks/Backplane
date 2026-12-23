package dev.backplane.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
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
    @Test fun comments_whose_lines_left_the_diff_are_listed_with_their_file_or_above_the_page() {
        assertEquals(listOf("k2"), ReviewModel.unplaced(page, "a.rs").map { it.id })
        assertEquals(listOf("k3"), ReviewModel.unplaced(page, null).map { it.id })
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
}
