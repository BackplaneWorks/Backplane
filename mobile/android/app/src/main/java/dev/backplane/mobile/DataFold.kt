package dev.backplane.mobile

// A thread's rows as the desktop draws them: a run of thoughts, tool calls and design steps is one row, opened with a tap (the hub's present/thread.rs `entries`, whose
// words test/mobile/fold_labels.json holds this file to: DataFoldTest). The same as the iOS app's DataFold.swift. Pure: entries in, rows out.
data class DFold(val id: String, val items: List<DEntry>, val label: String, val live: Boolean)

sealed interface DRow {
    val id: String
    data class Entry(val entry: DEntry) : DRow { override val id get() = entry.id }
    data class Fold(val fold: DFold) : DRow { override val id get() = "fold:" + fold.id }
}

object DataFold {
    // Same estimate as desktop and Web. Tool previews show up to three
    // lines and closed thoughts one. Expanded details get their own footer.
    fun detailLines(text: String): Int {
        var lines = 1
        var column = 0
        for (c in text) {
            if (c.isLowSurrogate()) continue
            if (c == '\n') { lines++; column = 0 }
            else {
                if (column == 64) { lines++; column = 0 }
                column++
            }
            if (lines >= 8) break
        }
        return lines
    }

    fun needsCollapse(items: List<DEntry>) = items.size >= 5 ||
        items.sumOf { if (isThought(it)) 1 else minOf(3, detailLines(it.text)) } >= 8

    fun toggle(open: Set<String>, key: String) = if (key in open) open - key else open + key

    fun isThought(e: DEntry) = e.kind == "note" && (e.tone == "thinking" || (e.folds && e.tone.isEmpty()))

    private fun hasContent(e: DEntry) = e.ask != null || e.push != null || e.card.isNotEmpty() ||
        e.attachments.isNotEmpty() || e.images.isNotEmpty() || e.attached.isNotEmpty() || e.files.isNotEmpty() || e.refs.isNotEmpty()

    fun folds(e: DEntry) = (e.kind == "tool" || e.kind == "step" || isThought(e)) && e.tone != "error" && !hasContent(e)
    private fun calls(n: Int) = "$n tool ${if (n == 1) "call" else "calls"}"
    private fun steps(n: Int) = "$n design ${if (n == 1) "change" else "changes"}"

    /** A thought shut (data/1 `folds`): its first line with words, " …" when more follows (the desktop's screens/thought.rs `head_line`; test/mobile/thought_lines.json). */
    fun thoughtLine(text: String): String {
        val t = text.trim()
        val first = t.split("\n").map { it.trim() }.firstOrNull { it.isNotEmpty() } ?: ""
        return if (first.length < t.length) "$first …" else first
    }

    fun label(run: List<DEntry>, live: Boolean): String {
        val tools = run.filter { it.kind == "tool" }
        val d = run.count { it.kind == "step" }
        val parts = mutableListOf<String>()
        if (run.any(::isThought)) parts += "thinking"
        if (tools.isNotEmpty()) parts += calls(tools.size)
        val last = tools.lastOrNull()
        if (last != null && live && !isThought(run.last())) {
            val name = last.tool?.name ?: ""
            val first = (last.text.split('\n').map { it.trim() }.firstOrNull { it.isNotEmpty() } ?: "").take(160)
            val what = if (name == "To-do" || first.isEmpty()) name else first
            if (d > 0) parts += steps(d)
            parts += "running: $what"
        } else {
            val names = tools.asSequence().mapNotNull { it.tool?.name }.filter { it != "To-do" }.distinct().take(4).toList()
            if (names.isNotEmpty()) parts += names.take(3).joinToString(", ") + if (names.size > 3) ", …" else ""
            if (d > 0) parts += steps(d)
        }
        return parts.joinToString(" · ")
    }

    /** `running`: the thread's turn runs, so a run at the very end of the thread is still growing. `split`: runs the reader opened, by first
     *  entry; older entries that arrive before one fold on their own, so the open run keeps its id, its state and its place. */
    fun rows(all: List<DEntry>, running: Boolean, split: Set<String> = emptySet()): List<DRow> {
        // Older snapshots cleared the live flag but kept the synthetic ID.
        // A :stopped message was committed when the turn was interrupted.
        val entries = all.filterNot { e ->
            val partial = e.kind == "assistant" && (e.live || (e.id.startsWith("live:") && !e.id.endsWith(":stopped")))
            e.agentOnly || partial || (e.kind == "assistant" && e.text.isBlank() && !hasContent(e))
        }
        val out = ArrayList<DRow>(); var i = 0
        while (i < entries.size) {
            if (!folds(entries[i])) { out += DRow.Entry(entries[i]); i++; continue }
            var j = i
            while (j < entries.size && folds(entries[j]) && (j == i || entries[j].id !in split)) j++
            val run = entries.subList(i, j); val live = running && j == entries.size
            out += DRow.Fold(DFold(run[0].id, run.toList(), label(run, live), live))
            i = j
        }
        return out
    }

    /** The list's key for each row; a run's and an entry's never meet ("f:", "e:"; an entry's id is whatever a client sent). A run is named by its first entry, which changes when older entries join its front; the list would lose the
     *  row it holds its place by and jump. So a run keeps the key it was first shown under: `shown` is those entries, and grows here. */
    fun keys(rows: List<DRow>, shown: MutableSet<String>): List<String> = rows.map { r ->
        if (r !is DRow.Fold) return@map "e:${r.id}"
        val first = r.fold.items.lastOrNull { it.id in shown }?.id ?: r.fold.id
        shown += first
        "f:$first"
    }
}
