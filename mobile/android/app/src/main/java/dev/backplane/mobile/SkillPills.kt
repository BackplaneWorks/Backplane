package dev.backplane.mobile

// Reference words drawn as pills, in a sent message and in the draft (docs/PHONE-DATA.md, Pills): `@bot`, `>thread`, `%project`, `#room`,
// `&model`, `~machine` and `$skill`. The text keeps its characters, so what is copied, sent and undone is the text as written; these
// functions only say which words are pills and how the caret treats one. The same rules are in web/src/skill-pills.ts, the desktop client,
// the hub (agents/skills.rs `mention_tokens`, session/mention.rs `sigil_words`) and the iOS app; test/fixtures/skill_pills.json holds the
// cases all of them pass (SkillPillsTest). Offsets are UTF-16 units, as String's are.

/** A reference word: `[start, end)` and the word as written, with its sigil. */
data class PillToken(val start: Int, val end: Int, val word: String)
/** A pill's place in the text: `[start, end)`. */
data class PillRange(val start: Int, val end: Int)

object SkillPills {
    /** Keep repeated words in order so moving a machine tag changes the cache scope. */
    fun machineScope(tokens: List<PillToken>): String =
        if (tokens.none { it.word.startsWith('~') }) "" else tokens.map { it.word }.filter { it.first() in "~%>" }.joinToString(" ")

    // white space as the shared rules have it (JavaScript's `\s`)
    private fun isSpace(c: Char) = c == ' ' || c in '\t'..'\r' || c == '\u00A0' || c == '\u1680' || c in '\u2000'..'\u200A' ||
        c == '\u2028' || c == '\u2029' || c == '\u202F' || c == '\u205F' || c == '\u3000' || c == '\uFEFF'
    private fun isOpen(c: Char) = c == '(' || c == '[' || c == '"' || c == '\'' || c == '`'
    private fun isAsciiAlnum(c: Char) = c in '0'..'9' || c in 'A'..'Z' || c in 'a'..'z'
    private fun isNameChar(c: Char) = isAsciiAlnum(c) || c == '-' || c == '_' || c == ':'
    private fun closes(text: String, at: Int): Boolean {
        if (at >= text.length) return true
        val c = text[at]
        if (isSpace(c)) return true
        if (c == '.') return !(at + 1 < text.length && isAsciiAlnum(text[at + 1]))
        return c == ',' || c == ';' || c == '!' || c == '?' || c == ')' || c == ']' || c == '}' || c == '"' || c == '\'' || c == '`'
    }

    /**
     * The `$name` words of `text`: a `$` at the start, after white space or after an opening bracket or quote, then letters, digits,
     * `-`, `_` and `:`, ended by the end, white space or closing punctuation (`$HOME/x` and `$a.md` are no words).
     */
    fun skillTokens(text: String): List<PillToken> {
        if (text.indexOf('$') < 0) return emptyList()
        val out = ArrayList<PillToken>()
        var i = 0
        while (i < text.length) {
            if (text[i] != '$' || !(i == 0 || isSpace(text[i - 1]) || isOpen(text[i - 1]))) { i += 1; continue }
            var end = i + 1
            while (end < text.length && isNameChar(text[end])) end += 1
            if (end > i + 1 && closes(text, end)) out.add(PillToken(i, end, text.substring(i, end)))
            i = maxOf(end, i + 1)
        }
        return out
    }

    private fun isRefSigil(c: Char) = c == '@' || c == '>' || c == '%' || c == '#' || c == '&' || c == '~'
    private fun isRefTail(c: Char) = c == '.' || c == ',' || c == ':' || c == ';' || c == '!' || c == '?' || c == ')' || c == '"' || c == '\'' || c == '`'

    /**
     * The other reference words of `text` (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`), as the hub cuts them
     * (session/mention.rs `sigil_words`): a run with no white space, its opening brackets and quotes off the front, its punctuation (and a
     * `]` no `[` opens) off the end, that starts with a sigil and has something after it.
     */
    fun refTokens(text: String): List<PillToken> {
        val out = ArrayList<PillToken>()
        var i = 0
        while (i < text.length) {
            if (isSpace(text[i]) || text[i] in ",;") { i += 1; continue }
            var stop = i
            while (stop < text.length && !isSpace(text[stop]) && text[stop] !in ",;") stop += 1
            var start = i
            while (start < stop && (isOpen(text[start]) || text[start] == '{')) start += 1
            var end = stop
            while (end > start) {
                if (isRefTail(text[end - 1]) || text[end - 1] == '}') { end -= 1; continue }
                if (text[end - 1] == ']') {
                    var open = 0; var shut = 0
                    for (k in start until end) { if (text[k] == '[') open += 1 else if (text[k] == ']') shut += 1 }
                    if (shut > open) { end -= 1; continue }
                }
                break
            }
            if (end - start > 1 && isRefSigil(text[start])) out.add(PillToken(start, end, text.substring(start, end)))
            i = stop
        }
        return out
    }

    /** Every reference word of `text`, in order: its `$skill` words and the words of the other sigils. */
    fun pillTokens(text: String): List<PillToken> {
        val refs = refTokens(text)
        val skills = skillTokens(text)
        if (skills.isEmpty()) return refs
        if (refs.isEmpty()) return skills
        return (skills + refs).sortedBy { it.start }
    }

    /**
     * The word being typed (its start), which stays plain text until the caret leaves it: `prev` is the one before this change. A change
     * that types inside a word (no white space, not the whole word at once) makes that word live; a deletion keeps the live word live;
     * anything else (a paste of a whole word, a pick, the caret going elsewhere) ends it.
     */
    fun nextLive(prev: Int?, oldText: String, newText: String, caret: Int): Int? {
        val tokens = pillTokens(newText)
        fun holds(t: PillToken?) = t != null && caret > t.start && caret <= t.end
        fun kept(): Int? = (if (prev == null) null else tokens.firstOrNull { it.start == prev })?.takeIf(::holds)?.start
        if (oldText == newText) return kept()
        var p = 0
        val max = minOf(oldText.length, newText.length)
        while (p < max && oldText[p] == newText[p]) p += 1
        var s = 0
        while (s < max - p && oldText[oldText.length - 1 - s] == newText[newText.length - 1 - s]) s += 1
        val ins = newText.substring(p, newText.length - s)
        if (ins.isEmpty()) return kept()
        if (ins.any(::isSpace)) return null
        val t = tokens.firstOrNull { it.start <= p && p + ins.length <= it.end }
        if (t == null || !holds(t) || ins.length >= t.end - t.start) return null
        return t.start
    }

    /** The words drawn as pills: those the hub has a word about (`known`), but for the one being typed. */
    fun pillRanges(text: String, known: (String) -> Boolean, live: Int?): List<PillRange> =
        pillTokens(text).filter { it.start != live && known(it.word) }.map { PillRange(it.start, it.end) }

    private fun inside(pills: List<PillRange>, at: Int): PillRange? = pills.firstOrNull { at > it.start && at < it.end }

    /** A place inside a pill goes to its nearer edge (its end when as near). */
    fun snapNearest(pills: List<PillRange>, at: Int): Int {
        val p = inside(pills, at) ?: return at
        return if (at - p.start < p.end - at) p.start else p.end
    }

    /** The caret moved from `prev` to `next`: one step into a pill from an edge crosses it, any other place inside goes to the nearer edge. */
    fun snapCaret(pills: List<PillRange>, prev: Int, next: Int): Int {
        val p = inside(pills, next) ?: return next
        if (prev == p.end && next == p.end - 1) return p.start
        if (prev == p.start && next == p.start + 1) return p.end
        return snapNearest(pills, next)
    }

    /** A selection never ends inside a pill: each end goes outward to take the whole pill. */
    fun snapSelection(pills: List<PillRange>, start: Int, end: Int): PillRange {
        if (start == end) { val at = snapNearest(pills, start); return PillRange(at, at) }
        return PillRange(inside(pills, start)?.start ?: start, inside(pills, end)?.end ?: end)
    }

    /** Backspace with the caret after a pill removes the pill. */
    fun backspaceRange(pills: List<PillRange>, caret: Int): PillRange? = pills.firstOrNull { it.end == caret }

    /** Delete with the caret before a pill removes the pill. */
    fun deleteRange(pills: List<PillRange>, caret: Int): PillRange? = pills.firstOrNull { it.start == caret }

    /** Left (`dir` -1) or Right (1) from `caret`: across a pill in one step, else null (the key does what it does). */
    fun stepOver(pills: List<PillRange>, caret: Int, dir: Int): Int? =
        if (dir < 0) pills.firstOrNull { it.end == caret }?.start else pills.firstOrNull { it.start == caret }?.end

    /**
     * How far a pill's box reaches past its word on one side: `space` is the width of the white space next to it there (null at a line's
     * edge, where nothing is beside it). `clear` of the space stays empty, so the box never sits against the neighbouring word in a
     * proportional font; `shared`: the neighbour is a pill too, whose box reaches into the same space, so each takes half of what is left.
     * The reach is at most `wide` (a wide space, a line's edge) and at least `tight`.
     */
    fun reach(space: Float?, clear: Float, tight: Float, wide: Float, shared: Boolean = false): Float =
        if (space == null) wide else ((space - clear) / (if (shared) 2 else 1)).coerceIn(tight, wide)

    /** A composer value as these rules see it: the text, the selection (`start` is its anchor, so it may be after `end`) and whether the keyboard is composing a word. */
    data class Value(val text: String, val start: Int, val end: Int, val composing: Boolean = false)
    /** What the composer keeps of a change: the value to show and the word being typed. `rewritten`: the text is not the keyboard's own (a pill was removed whole), so its composition is over. */
    data class Edit(val text: String, val start: Int, val end: Int, val live: Int?, val rewritten: Boolean = false)

    /**
     * The composer's value went from `old` to `new` (a key, a tap, a drag, the keyboard's own edit): what to show instead. A pill is one
     * thing: Backspace right after one and Delete right before one remove it whole (the change is exactly that one character gone), and
     * the selection never rests inside one. While the keyboard composes, its own edit and caret are kept as they are (a rewrite there
     * breaks autocorrect and swipe typing), but for the pill removed whole; a move of the selection alone is always snapped.
     */
    fun edit(known: (String) -> Boolean, live: Int?, old: Value, new: Value): Edit {
        if (old.start == old.end && new.start == new.end && new.text.length == old.text.length - 1) {
            val c = old.start
            val was = pillRanges(old.text, known, live)
            val cut = when {
                c > 0 && new.start == c - 1 && new.text == old.text.removeRange(c - 1, c) -> backspaceRange(was, c)
                c < old.text.length && new.start == c && new.text == old.text.removeRange(c, c + 1) -> deleteRange(was, c)
                else -> null
            }
            if (cut != null) {
                val t = old.text.removeRange(cut.start, cut.end)
                return Edit(t, cut.start, cut.start, nextLive(live, old.text, t, cut.start), rewritten = true)
            }
        }
        val now = nextLive(live, old.text, new.text, new.end)
        val pills = pillRanges(new.text, known, now)
        val typed = new.text != old.text
        if (pills.isEmpty() || (typed && new.composing)) return Edit(new.text, new.start, new.end, now)
        if (new.start == new.end) {
            val at = if (!typed && old.start == old.end) snapCaret(pills, old.start, new.start) else snapNearest(pills, new.start)
            return Edit(new.text, at, at, now)
        }
        val r = snapSelection(pills, minOf(new.start, new.end), maxOf(new.start, new.end))
        return if (new.start <= new.end) Edit(new.text, r.start, r.end, now) else Edit(new.text, r.end, r.start, now)
    }
}
