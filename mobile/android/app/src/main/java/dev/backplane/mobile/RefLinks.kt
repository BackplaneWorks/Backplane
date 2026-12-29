package dev.backplane.mobile

// A Backplane reference in a message (`t1798070661-…`, `backplane://thread/…`) is shown by the name the hub gives it (an entry's `links`,
// docs/links.md), never by its id. Pure Kotlin (RefLinksTest); the iOS app's RefLinks.swift is the same rules, and web/src/ref-links.ts the web's.

/** What the hub calls one reference: [ref] the address as the message gives it, [text] `%Project · Title`, [open] what a tap opens when it is not [ref]. */
data class DNamedLink(val ref: String, val kind: String, val text: String, val project: String = "", val state: String = "", val open: String = "")

private const val URI = "backplane://[a-z]+[/?][^\\s<>()\"'`\\]]+"
private const val BARE = "(?<![A-Za-z0-9_/~.-])(?:[A-Za-z0-9._-]+~)?[tr]\\d{10,}-\\d+(?![A-Za-z0-9_-])"
private val reMd = Regex("\\\\.|(`+)(.+?)\\1(?!`)|(!?)\\[((?:[^\\[\\]\\\\]|\\\\.)*)]\\(\\s*<?([^)\\s>]+)>?(?:\\s+\"[^\"]*\")?\\s*\\)|($URI)|($BARE)")
private val rePlain = Regex("($URI)|($BARE)")
private val reBareWhole = Regex("^(?:[A-Za-z0-9._-]+~)?([tbpr])\\d{10,}-\\d+$")
private val reNamed = Regex("^backplane://(thread|project|room|bot)/[^/?#]+(?:[?#].*)?$")
private val reOpen = Regex("^backplane://open\\?thread=([^&#]+)$")
private val rePending = Regex("^pending(?::\\s*|$)", RegexOption.IGNORE_CASE)

/** The address of a reference that is shown by name, from the word it is written as; null for anything else. */
fun refUri(word: String): String? {
    val w = word.trim()
    reOpen.find(w)?.let { return "backplane://thread/" + it.groupValues[1] }
    if (reNamed.matches(w)) return w
    return when (reBareWhole.find(w)?.groupValues?.get(1)) { "t" -> "backplane://thread/$w"; "r" -> "backplane://room/$w"; else -> null }
}
fun refKind(uri: String): String = reNamed.find(uri)?.groupValues?.get(1) ?: ""

/** The words for a reference the hub has no name for: (kind, known to be missing, on another machine). */
typealias RefWords = (String, Boolean, Boolean) -> String

private fun said(uri: String, label: String, link: DNamedLink?, words: RefWords): String {
    val own = label.replace("`", "").replace("**", "").trim()
    if (own.isNotEmpty() && !own.startsWith("backplane://") && !reBareWhole.matches(own)) {
        val p = link?.project.orEmpty()
        return if (p.isEmpty() || link?.kind != "thread" || own.startsWith("%") || own.contains(p, ignoreCase = true)) own else "%$p · $own"
    }
    return if (link == null || link.state == "missing") words(refKind(uri), link != null, uri.substringBefore('#').contains('~')) else link.text
}
private fun find(uri: String, links: List<DNamedLink>) = uri.substringBefore('#').substringBefore('?').let { k -> links.firstOrNull { it.ref == k } }
private fun target(uri: String, link: DNamedLink?) = if (link == null || link.open.isEmpty()) uri else link.open + (if ('#' in uri) "#" + uri.substringAfter('#') else "")
private fun esc(s: String) = buildString { for (c in s) { if (c in "\\`*_[]~|<>!") append('\\'); append(c) } }
private fun name(path: String) = path.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\')

/** [text] (Markdown) with each reference as a link that says its name, and a picture of [images] named in it as its words: the picture is drawn by itself. */
fun nameLinks(text: String, links: List<DNamedLink>, images: List<String> = emptyList(), words: RefWords): String {
    if (!text.contains("backplane://") && images.isEmpty() && !rePlain.containsMatchIn(text)) return text
    var fence = ""
    return text.split('\n').joinToString("\n") { line ->
        val t = line.trimStart()
        val mark = if (t.startsWith("```")) "```" else if (t.startsWith("~~~")) "~~~" else ""
        if (mark.isNotEmpty() && (fence.isEmpty() || fence == mark)) { fence = if (fence.isEmpty()) mark else ""; line }
        else if (fence.isNotEmpty()) line
        else named(line, links, images, words)
    }
}
private fun named(line: String, links: List<DNamedLink>, images: List<String>, words: RefWords): String {
    val out = StringBuilder(); var at = 0
    fun put(uri: String, label: String) { val l = find(uri, links); out.append('[').append(esc(said(uri, label, l, words))).append("](").append(target(uri, l)).append(')') }
    for (m in reMd.findAll(line)) {
        out.append(line, at, m.range.first); at = m.range.last + 1
        val g = m.groups
        when {
            g[2] != null -> refUri(g[2]!!.value)?.let { put(it, "") } ?: out.append(m.value)
            g[5] != null -> {
                val dest = g[5]!!.value; val uri = refUri(dest)?.takeIf { dest.startsWith("backplane://") }
                val path = fileUrlPath(dest) ?: dest
                if (g[3]!!.value == "!") {
                    if (path in images) out.append('[').append(esc(g[4]!!.value.replace(rePending, "").ifEmpty { name(path) })).append("](").append(dest).append(')')
                    else out.append(m.value)
                } else if (uri != null) put(uri, g[4]!!.value) else out.append(m.value)
            }
            g[6] != null || g[7] != null -> {
                val raw = m.value.trimEnd('.', ',', ';', ':', '!', '?', '*', '_'); val uri = refUri(raw)
                if (uri == null) out.append(m.value) else { put(uri, ""); out.append(m.value, raw.length, m.value.length) }
            }
            else -> out.append(m.value)
        }
    }
    return out.append(line, at, line.length).toString()
}

/** Plain text (a person's own message) with its references by name: the text to show and where each link stands in it. */
data class NamedText(val text: String, val links: List<Triple<Int, Int, String>>)
fun nameText(text: String, links: List<DNamedLink>, words: RefWords): NamedText {
    val out = StringBuilder(); val spans = ArrayList<Triple<Int, Int, String>>(); var at = 0
    for (m in rePlain.findAll(text)) {
        val raw = m.value.trimEnd('.', ',', ';', ':', '!', '?'); val uri = refUri(raw) ?: continue
        out.append(text, at, m.range.first); at = m.range.first + raw.length
        val l = find(uri, links); val start = out.length
        out.append(said(uri, "", l, words)); spans += Triple(start, out.length, target(uri, l))
    }
    return NamedText(out.append(text, at, text.length).toString(), spans)
}
/** [linkRuns] of a [NamedText]: the names are links, what is between them is read as before. */
fun namedRuns(n: NamedText): List<Pair<String, String?>> {
    val out = ArrayList<Pair<String, String?>>(); var at = 0
    for ((a, b, url) in n.links) { if (a > at) out += linkRuns(n.text.substring(at, a)); out += n.text.substring(a, b) to url; at = b }
    if (at < n.text.length) out += linkRuns(n.text.substring(at))
    return out
}

/** The app's own words for a reference with no name. */
val refWords: RefWords = { kind, missing, away ->
    if (!missing) when (kind) { "project" -> Msg.pill_kind_project; "room" -> Msg.pill_kind_room; "bot" -> Msg.pill_kind_bot; else -> Msg.pill_kind_thread }
    else when (kind) { "project" -> Msg.ref_project_unknown; "room" -> Msg.ref_room_unknown; "bot" -> Msg.ref_bot_unknown; else -> if (away) Msg.ref_thread_away else Msg.ref_thread_unknown }
}
fun parseNamedLinks(a: org.json.JSONArray?): List<DNamedLink> = if (a == null) emptyList() else (0 until a.length()).mapNotNull { a.optJSONObject(it) }.mapNotNull { o ->
    val text = o.optString("text"); val ref = o.optString("ref")
    if (ref.isEmpty() || text.isEmpty()) null else DNamedLink(ref, o.optString("kind"), text, o.optString("project"), o.optString("state"), o.optString("open"))
}
fun namedLinksJson(l: List<DNamedLink>) = org.json.JSONArray(l.map { org.json.JSONObject().put("ref", it.ref).put("kind", it.kind).put("text", it.text).put("project", it.project).put("state", it.state).put("open", it.open) })

/** The wait before a picture that is still being made is asked for again: 1 s at first, never more than 30 s. */
fun pictureAgainMs(tries: Int): Long = minOf(30_000L, 1000L shl minOf(tries, 5))
