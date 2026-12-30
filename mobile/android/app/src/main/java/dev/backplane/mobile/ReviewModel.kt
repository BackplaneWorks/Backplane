package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

/** The Diff page's model: what the hub sends (`viewer.review`, native/host/src/files/codeview.rs) and the few pure functions the view
 *  lays it out with. The hub reads the diff, colours the lines, marks the changed words, says what is staged and where each comment
 *  sits; nothing here reads a diff or compares text. Pure (ReviewModelTest); the twins are web/src/viewers/diff-model.ts and
 *  ReviewModel.swift. */
object ReviewModel {
    /** A run of one colour: class 0..6 a kind of word (1 keyword, 2 string, 3 comment, 4 number, 5 type, 6 function), +8 when the word changed. */
    data class Run(val cls: Int, val text: String)

    /** One row: k 0 context, 1 added, 2 removed, 3 a note ("\ No newline at end of file"), 4 a hunk's header. `i`: its index in its hunk
     *  (what `viewer.hunk` takes as `lines`); `s`: staged already; `c`: ids of the comments whose last line this is; a header carries
     *  `h` (the hunk's id), `a` (its actions) and `st` (how much of it is staged). */
    data class Row(
        val k: Int, val t: String, val o: String = "", val n: String = "", val i: Int? = null, val g: List<Run> = emptyList(),
        val s: Boolean = false, val c: List<String> = emptyList(), val h: String = "", val a: List<String> = emptyList(), val st: String = "",
    )
    /** The line an editor opens a changed file at: its first added line, else where its first removed line was, else 1. */
    fun firstChanged(lines: List<Row>): Int =
        (lines.firstOrNull { it.k == 1 }?.n?.trim()?.toIntOrNull() ?: lines.firstOrNull { it.k == 2 }?.o?.trim()?.toIntOrNull())?.takeIf { it > 0 } ?: 1
    data class File(
        val name: String, val from: String = "", val status: String = "modified", val add: Int = 0, val del: Int = 0, val binary: Boolean = false,
        val big: Boolean = false, val acts: List<String> = emptyList(), val st: String = "", val lines: List<Row> = emptyList(),
    )
    data class Reply(val id: String, val text: String, val by: String, val at: Long)
    /** state: held (in the review being written), open (sent to the agent) or resolved. */
    data class Comment(
        val id: String, val file: String, val side: String = "new", val l0: Int = 0, val l1: Int = 0, val place: String = "", val text: String = "",
        val by: String = "", val at: Long = 0, val state: String = "held", val placed: Boolean = true, val hunk: String = "", val snip: String = "",
        val replies: List<Reply> = emptyList(),
    )
    data class Scope(val id: String, val label: String, val n: Int?)
    data class Page(
        val summary: String = "", val scope: String = "thread", val scopes: List<Scope> = emptyList(), val context: Int = 3,
        val files: List<File> = emptyList(), val comments: List<Comment> = emptyList(), val held: Int = 0, val open: Int = 0,
        val undo: String = "", val more: Int = 0,
    )

    // ---- the hub's JSON (tolerant: a field that is missing is its empty value)
    private fun strings(a: JSONArray?): List<String> = if (a == null) emptyList() else (0 until a.length()).map { a.optString(it) }.filter { it.isNotEmpty() }
    private fun <T> objects(a: JSONArray?, f: (JSONObject) -> T): List<T> = if (a == null) emptyList() else (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map(f)

    fun row(o: JSONObject): Row {
        val g = o.optJSONArray("g")
        val runs = if (g == null) emptyList() else (0 until g.length()).mapNotNull { g.optJSONArray(it) }.map { Run(it.optInt(0), it.optString(1)) }
        return Row(
            k = o.optInt("k"), t = o.optString("t"), o = o.optString("o"), n = o.optString("n"), i = if (o.has("i") && !o.isNull("i")) o.optInt("i") else null,
            g = runs, s = o.optBoolean("s"), c = strings(o.optJSONArray("c")), h = o.optString("h"), a = strings(o.optJSONArray("a")), st = o.optString("st"),
        )
    }
    fun file(o: JSONObject) = File(
        name = o.optString("name"), from = o.optString("from"), status = o.optString("status"), add = o.optInt("add"), del = o.optInt("del"),
        binary = o.optBoolean("binary"), big = o.optBoolean("big"), acts = strings(o.optJSONArray("acts")), st = o.optString("st"),
        lines = objects(o.optJSONArray("lines"), ::row),
    )
    fun comment(o: JSONObject) = Comment(
        id = o.optString("id"), file = o.optString("file"), side = o.optString("side", "new"), l0 = o.optInt("l0"), l1 = o.optInt("l1"),
        place = o.optString("place"), text = o.optString("text"), by = o.optString("by"), at = o.optLong("at"), state = o.optString("state", "held"),
        placed = o.optBoolean("placed", true), hunk = o.optString("hunk"), snip = o.optString("snip"),
        replies = objects(o.optJSONArray("replies")) { Reply(it.optString("id"), it.optString("text"), it.optString("by"), it.optLong("at")) },
    )
    fun page(o: JSONObject) = Page(
        summary = o.optString("summary"), scope = o.optString("scope", "thread"),
        scopes = objects(o.optJSONArray("scopes")) { Scope(it.optString("id"), it.optString("label"), if (it.has("n") && !it.isNull("n")) it.optInt("n") else null) },
        context = o.optInt("context", 3), files = objects(o.optJSONArray("files"), ::file), comments = objects(o.optJSONArray("comments"), ::comment),
        held = o.optInt("held"), open = o.optInt("open"), undo = o.optString("undo"), more = o.optInt("more"),
    )

    // ---- two columns
    /** A row of the two-column layout: a removed line beside the line that replaced it, or a row across both; li/ri are the rows'
     *  indices in the file's lines (-1 for an empty side). */
    data class SplitRow(val left: Row?, val right: Row?, val full: Row?, val li: Int, val ri: Int)

    /** Two columns from the rows: context on both sides, the i-th of a run of removals beside the i-th of the additions after it. */
    fun splitRows(lines: List<Row>): List<SplitRow> {
        val out = ArrayList<SplitRow>()
        var i = 0
        while (i < lines.size) {
            val r = lines[i]
            if (r.k == 0) { out.add(SplitRow(r, r, null, i, i)); i++; continue }
            if (r.k != 1 && r.k != 2) { out.add(SplitRow(null, null, r, i, i)); i++; continue }
            val dels = ArrayList<Int>(); val adds = ArrayList<Int>(); val notes = ArrayList<Int>()
            while (i < lines.size && (lines[i].k == 2 || (lines[i].k == 3 && dels.isNotEmpty() && adds.isEmpty()))) { (if (lines[i].k == 2) dels else notes).add(i); i++ }
            while (i < lines.size && (lines[i].k == 1 || (lines[i].k == 3 && adds.isNotEmpty()))) { (if (lines[i].k == 1) adds else notes).add(i); i++ }
            for (j in 0 until maxOf(dels.size, adds.size)) {
                val l = if (j < dels.size) dels[j] else -1
                val a = if (j < adds.size) adds[j] else -1
                out.add(SplitRow(if (l < 0) null else lines[l], if (a < 0) null else lines[a], null, l, a))
            }
            for (x in notes) out.add(SplitRow(null, null, lines[x], x, x))
        }
        return out
    }

    // ---- unchanged stretches
    /** A stretch of unchanged lines put away: rows `from..to` (inclusive) of the file's lines. */
    data class Fold(val from: Int, val to: Int)

    /** The unchanged stretches worth putting away: a run of context longer than `2 * keep + min` keeps `keep` lines at each end (at one
     *  end only when it touches a hunk's header or the file's end). A row with a comment is never put away. */
    fun foldContext(lines: List<Row>, keep: Int = 3, min: Int = 4): List<Fold> {
        val out = ArrayList<Fold>()
        var i = 0
        while (i < lines.size) {
            if (lines[i].k != 0) { i++; continue }
            var j = i
            while (j < lines.size && lines[j].k == 0) j++
            // [i, j) is a run of context
            val top = if (i > 0 && lines[i - 1].k == 4) 0 else keep
            val bottom = if (j >= lines.size || lines[j].k == 4) 0 else keep
            var from = i + top
            val to = j - 1 - bottom
            // cut around commented rows: fold only stretches free of them
            var x = from
            while (x <= to + 1) {
                if (x > to || lines[x].c.isNotEmpty()) {
                    if (x - from >= min) out.add(Fold(from, x - 1))
                    from = x + 1
                }
                x++
            }
            i = j
        }
        return out
    }

    // ---- what a selection names
    /** The hunk a row belongs to: the index of its header row, -1 before the first. */
    fun hunkOf(lines: List<Row>, row: Int): Int {
        var i = minOf(row, lines.size - 1)
        while (i >= 0) { if (lines[i].k == 4) return i; i-- }
        return -1
    }

    data class Anchor(val side: String, val l0: Int, val l1: Int)

    /** The lines a comment written on rows a..b (any order) is about: the new side's, or the old side's when only removed lines were picked. */
    fun commentAnchor(lines: List<Row>, a: Int, b: Int): Anchor? {
        val lo = maxOf(0, minOf(a, b)); val hi = minOf(lines.size - 1, maxOf(a, b))
        if (lo > hi) return null
        val rows = lines.subList(lo, hi + 1).filter { it.k == 0 || it.k == 1 || it.k == 2 }
        if (rows.isEmpty()) return null
        val side = if (rows.all { it.k == 2 }) "old" else "new"
        val nums = rows.map { (if (side == "old") it.o else it.n).toIntOrNull() ?: 0 }.filter { it > 0 }
        if (nums.isEmpty()) return null
        return Anchor(side, nums.min(), nums.max())
    }

    data class Target(val hunk: String, val acts: List<String>, val lines: List<Int>)

    /** What Stage, Unstage or Discard of rows a..b names: the hunk and the indices of the changed lines picked in it. Null when the rows
     *  hold no change or reach into another hunk (one patch is one hunk). */
    fun lineTarget(lines: List<Row>, a: Int, b: Int): Target? {
        val lo = minOf(a, b); val hi = maxOf(a, b)
        if (lo < 0 || hi >= lines.size) return null
        val h = hunkOf(lines, lo)
        if (h < 0 || hunkOf(lines, hi) != h) return null
        val picked = lines.subList(lo, hi + 1).filter { (it.k == 1 || it.k == 2) && it.i != null }.map { it.i!! }
        val head = lines[h]
        if (picked.isEmpty() || head.h.isEmpty() || head.a.isEmpty()) return null
        return Target(head.h, head.a, picked)
    }

    /** The header rows of a page in order, for "next change" and "previous change": (file index, row index). */
    fun hunkStops(files: List<File>): List<Pair<Int, Int>> {
        val out = ArrayList<Pair<Int, Int>>()
        files.forEachIndexed { fi, f -> f.lines.forEachIndexed { ri, r -> if (r.k == 4) out.add(fi to ri) } }
        return out
    }

    // ---- words and places
    data class Header(val range: String, val context: String)
    private val headerRe = Regex("^(@@ [^@]* @@) ?(.*)$")

    /** "@@ -12,3 +14,4 @@ fn main()" as its range and what follows it. */
    fun headerParts(t: String): Header {
        val m = headerRe.find(t) ?: return Header(t, "")
        return Header(m.groupValues[1], m.groupValues[2])
    }

    /** One letter for a file's status, and its tone (add, del or mod). */
    data class Status(val letter: String, val tone: String)
    fun statusBadge(status: String): Status = when (status) {
        "added" -> Status("A", "add")
        "deleted" -> Status("D", "del")
        "renamed" -> Status("R", "mod")
        "copied" -> Status("C", "mod")
        else -> Status("M", "mod")
    }

    /** The button's words (English: the catalog's text, drawn through Tr.t) for an action; `what` is hunk, lines or file. A phone has one
     *  word for putting lines back, in every scope: Discard. */
    fun actLabel(act: String, what: String = "hunk"): String {
        val noun = when (what) { "lines" -> " lines"; "file" -> " file"; else -> "" }
        return when (act) {
            "stage" -> "Stage$noun"
            "unstage" -> "Unstage$noun"
            "discard" -> "Discard$noun"
            else -> act
        }
    }

    /** How far (in characters of the code's one-width letters) the wrapped rest of a line is set in: under the line's own indentation
     *  (a tab is four) and two more, and never past `max`, so a deep line in a narrow column keeps room for its words. */
    fun hang(text: String, max: Int = 24): Int {
        var n = 0
        for (ch in text) { if (ch == ' ') n++ else if (ch == '\t') n += 4 else break }
        return minOf(n + 2, maxOf(0, max))
    }

    /** The comments of a file that sit on none of its rows (their lines left the diff), and (file null) those of files not in it. */
    fun unplaced(page: Page, file: String?): List<Comment> {
        val names = page.files.map { it.name }.toSet()
        return page.comments.filter { !it.placed && (if (file == null) it.file !in names else it.file == file) }
    }

    /** Whether two columns fit: under this width (dp) a split page is drawn in one column. */
    const val SPLIT_MIN_WIDTH = 720
    fun effectiveMode(pref: String, width: Int): String = if (pref == "split" && width >= SPLIT_MIN_WIDTH) "split" else "unified"
    /** Two columns were asked for and one is drawn (a phone held upright): the page says why while it is so. */
    fun fellBack(pref: String, width: Int): Boolean = pref == "split" && effectiveMode(pref, width) != "split"

    // ---- what the phone adds: a pick by taps, a place's words, and the page as the rows of one list
    /** The rows picked in a file: from the first number tapped (a) to the last (b), in either order. */
    data class Sel(val file: String, val a: Int, val b: Int) {
        val lo get() = minOf(a, b)
        val hi get() = maxOf(a, b)
        fun survives(old: List<File>, new: List<File>): Boolean {
            val prior = old.firstOrNull { it.name == file } ?: return false
            val next = new.firstOrNull { it.name == file } ?: return false
            return lo >= 0 && hi < next.lines.size && prior.lines == next.lines
        }
        fun has(f: String, row: Int) = f == file && row in lo..hi
    }

    /** A tap on a line number: it picks the line; another in the same file extends the pick to it; the one picked line again lets go. */
    fun pick(sel: Sel?, file: String, row: Int): Sel? = when {
        row < 0 -> sel
        sel == null || sel.file != file -> Sel(file, row, row)
        sel.a == sel.b && sel.a == row -> null
        else -> Sel(file, sel.a, row)
    }

    /** A comment's place as it is written: `file:12` or `file:12-14`. */
    fun place(file: String, at: Anchor): String = if (at.l0 == at.l1) "$file:${at.l1}" else "$file:${at.l0}-${at.l1}"

    /** Whether there is anything to commit or push: a file on the page, or a count in any scope. */
    fun hasChanges(page: Page): Boolean = page.files.isNotEmpty() || page.more > 0 || page.scopes.any { (it.n ?: 0) > 0 }

    /** One row of the page's list. `key` is its own in the list. */
    sealed class Item {
        abstract val key: String
        /** The line over the comments whose files left the diff. */
        data class StrayHead(override val key: String) : Item()
        /** A comment's card: under its line, or outdated under its file (or over the page). */
        data class Card(override val key: String, val id: String, val outdated: Boolean) : Item()
        data class FileHead(override val key: String, val fi: Int, val open: Boolean) : Item()
        /** A file with no lines to draw: `what` is binary, renamed or empty. */
        data class Note(override val key: String, val fi: Int, val what: String) : Item()
        data class Hunk(override val key: String, val fi: Int, val ri: Int) : Item()
        /** One row in one column (also a note row in two). */
        data class Line(override val key: String, val fi: Int, val ri: Int) : Item()
        /** One row of two columns: the rows' indices, -1 for an empty side. */
        data class Two(override val key: String, val fi: Int, val li: Int, val ri: Int) : Item()
        data class Folded(override val key: String, val fi: Int, val from: Int, val to: Int) : Item()
        data class More(override val key: String, val n: Int) : Item()
    }

    /** The page as the rows of one list: stray comments, then each file's header and (unless it is in `shut`) its outdated comments,
     *  hunks and lines, with unchanged stretches put away unless opened (`opened` holds "<file>:<from>") and each comment under its line. */
    fun layout(page: Page, split: Boolean, shut: Set<String>, opened: Set<String>): List<Item> {
        val out = ArrayList<Item>()
        val keys = HashSet<String>()
        fun key(k: String): String { var u = k; var n = 1; while (!keys.add(u)) { u = "$k#$n"; n++ }; return u }
        val known = page.comments.map { it.id }.toSet()
        val loose = unplaced(page, null)
        if (loose.isNotEmpty()) {
            out.add(Item.StrayHead(key("stray")))
            for (c in loose) out.add(Item.Card(key("c:stray:${c.id}"), c.id, true))
        }
        page.files.forEachIndexed { fi, f ->
            val open = f.name !in shut
            out.add(Item.FileHead(key("f:$fi"), fi, open))
            if (!open) return@forEachIndexed
            for (c in unplaced(page, f.name)) out.add(Item.Card(key("c:$fi:old:${c.id}"), c.id, true))
            if (f.binary) { out.add(Item.Note(key("n:$fi"), fi, "binary")); return@forEachIndexed }
            if (f.lines.isEmpty()) { out.add(Item.Note(key("n:$fi"), fi, if (f.status == "renamed") "renamed" else "empty")); return@forEachIndexed }
            val folds = foldContext(f.lines).filter { "${f.name}:${it.from}" !in opened }
            val foldAt = folds.associate { it.from to it.to }
            val hidden = BooleanArray(f.lines.size)
            for (x in folds) for (r in x.from..x.to) hidden[r] = true
            fun under(ri: Int) { for (id in f.lines[ri].c) if (id in known) out.add(Item.Card(key("c:$fi:$ri:$id"), id, false)) }
            if (!split) {
                f.lines.forEachIndexed { ri, r ->
                    foldAt[ri]?.let { out.add(Item.Folded(key("x:$fi:$ri"), fi, ri, it)) }
                    if (hidden[ri]) return@forEachIndexed
                    if (r.k == 4) { out.add(Item.Hunk(key("h:$fi:$ri"), fi, ri)); return@forEachIndexed }
                    out.add(Item.Line(key("l:$fi:$ri"), fi, ri))
                    under(ri)
                }
            } else {
                for (s in splitRows(f.lines)) {
                    val first = if (s.li >= 0) s.li else s.ri
                    foldAt[first]?.let { out.add(Item.Folded(key("x:$fi:$first"), fi, first, it)) }
                    if (hidden[first]) continue
                    val full = s.full
                    if (full != null) {
                        if (full.k == 4) out.add(Item.Hunk(key("h:$fi:${s.li}"), fi, s.li)) else { out.add(Item.Line(key("l:$fi:${s.li}"), fi, s.li)); under(s.li) }
                        continue
                    }
                    out.add(Item.Two(key("p:$fi:$first"), fi, s.li, s.ri))
                    if (s.left != null && s.li != s.ri) under(s.li)
                    if (s.right != null) under(s.ri)
                }
            }
        }
        if (page.more > 0) out.add(Item.More(key("more"), page.more))
        return out
    }
}
