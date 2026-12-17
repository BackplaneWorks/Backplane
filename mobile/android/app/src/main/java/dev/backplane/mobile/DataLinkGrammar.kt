package dev.backplane.mobile

// What in a message's text is a link, as the phone finds it (the iOS app's DataLinkGrammar.swift is the same rules): web addresses, backplane:// links, emails,
// phone numbers and file paths (src/x.rs:12). Pure Kotlin, so a unit test runs it without the app. The hub decides what a backplane:// link or a path opens
// (link.resolve); this only says where the link is and what to hand it.

/** A link in running text: [end] is just past it, [url] what a tap hands on: a web address, mailto:, tel:, backplane://, or `bppath:<path[:line]>`. */
data class LinkHit(val end: Int, val url: String)

const val PATH_SCHEME = "bppath:"

private val reEmail = Regex("^[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(\\.[A-Za-z0-9-]+)*\\.[A-Za-z]{2,}$")
private val rePath = Regex("^(?:~/|/|\\./|\\.\\./)?(?:[A-Za-z0-9_.@+-]+/)+[A-Za-z0-9_@+-][A-Za-z0-9_.@+-]*\\.[A-Za-z0-9]{1,10}(?::\\d{1,6}){0,2}(?:#L\\d{1,6}(?:-L?\\d{1,6})?)?$")
private val reFile = Regex("^[A-Za-z0-9_@+-][A-Za-z0-9_.@+-]*\\.(?:rs|swift|kt|kts|java|js|jsx|ts|tsx|py|go|c|h|cc|cpp|hpp|m|mm|md|markdown|txt|toml|json|yaml|yml|lock|sh|css|html|htm|sql|kicad_pcb|kicad_sch|kicad_pro|kicad_sym|kicad_mod|kicad_dru|PcbDoc|SchDoc|PrjPcb|pcbdoc|schdoc|prjpcb|PCBDOC|SCHDOC|PRJPCB|step|stp|sc|solidcraft|iges|igs|stl|3mf|obj|glb|gbr|gbrjob|gtl|gbl|gts|gbs|gto|gbo|gtp|gbp|gko|gm1|gml|drl|xln|dxf|zip|pdf|csv|log|ini|cfg|gradle|xml|svg|png|jpg|jpeg|webp|gif)(?::\\d{1,6}){0,2}(?:#L\\d{1,6}(?:-L?\\d{1,6})?)?$")
private val rePhone = Regex("^(?:(?:\\+\\d{1,3}[ .-]?)?(?:\\(\\d{3}\\)[ .-]?|\\d{3}[ .-])\\d{3}[ .-]\\d{4}(?!\\d)|\\+\\d{1,3}(?:[ .-]?\\d{2,4}){2,4}(?!\\d))")

fun isPathText(t: String) = !t.startsWith("http") && !t.contains("://") && (rePath.matches(t) || reFile.matches(t) || FileFetch.shareRoute(t) != null)
fun pathLink(p: String) = PATH_SCHEME + p
fun pathOf(url: String): String? = if (url.startsWith(PATH_SCHEME)) url.removePrefix(PATH_SCHEME) else fileUrlPath(url) ?: sandboxUrlPath(url)

private fun decodePercent(s: String): String {
    val out = java.io.ByteArrayOutputStream(s.length)
    var i = 0
    while (i < s.length) {
        val c = s[i]
        if (c == '%' && i + 2 < s.length) {
            val hi = s[i + 1].digitToIntOrNull(16)
            val lo = s[i + 2].digitToIntOrNull(16)
            if (hi != null && lo != null) {
                out.write((hi shl 4) or lo)
                i += 3
                continue
            }
        }
        out.write(c.toString().toByteArray(Charsets.UTF_8))
        i++
    }
    return out.toString(Charsets.UTF_8.name())
}

private val reLineFrag = Regex("^L\\d{1,6}(?:-L?\\d{1,6})?$")
private val reWinSlashDrive = Regex("^/[A-Za-z]:/.*")
private val reWinDrive = Regex("^[A-Za-z]:/.*")
private val reUrlScheme = Regex("^[A-Za-z][A-Za-z0-9+.-]*:.*")
private val reLineColon = Regex("^[^:/\\\\]+(?::\\d{1,6}){1,2}(?:#.*)?$")

/** Decodes a `sandbox:/...` (or `sandbox:///...`) URL emitted by sandboxed agents into a hub filesystem path. */
fun sandboxUrlPath(s: String): String? {
    val t = s.trim()
    if (t.length < 9 || !t.startsWith("sandbox:", ignoreCase = true)) return null
    var rest = t.substring(8)
    if (rest.startsWith("//localhost/")) rest = rest.removePrefix("//localhost")
    else if (rest.startsWith("///")) rest = rest.substring(2)
    var anchor = ""
    val hash = rest.indexOf('#')
    if (hash >= 0) {
        val frag = rest.substring(hash + 1)
        rest = rest.substring(0, hash)
        if (reLineFrag.matches(frag)) anchor = "#$frag"
    }
    val q = rest.indexOf('?')
    if (q >= 0) rest = rest.substring(0, q)
    var decoded = decodePercent(rest)
    if (reWinSlashDrive.matches(decoded)) decoded = decoded.substring(1)
    if (decoded.isEmpty() || decoded.contains('\u0000') || !(decoded.startsWith("/") || decoded.startsWith("~/") || reWinDrive.matches(decoded))) return null
    return decoded + anchor
}

/** Decodes a `file://` URL into a hub filesystem path (preserving `#L<line>` anchors, stripping other fragments/queries and `localhost`). */
fun fileUrlPath(s: String): String? {
    val t = s.trim()
    if (!t.startsWith("file://", ignoreCase = true)) return null
    var rest = t.substring(7)
    if (rest.startsWith("localhost/")) rest = rest.removePrefix("localhost")
    var anchor = ""
    val hash = rest.indexOf('#')
    if (hash >= 0) {
        val frag = rest.substring(hash + 1)
        rest = rest.substring(0, hash)
        if (reLineFrag.matches(frag)) anchor = "#$frag"
    }
    val q = rest.indexOf('?')
    if (q >= 0) rest = rest.substring(0, q)
    var decoded = decodePercent(rest)
    if (reWinSlashDrive.matches(decoded)) decoded = decoded.substring(1)
    if (decoded.isEmpty() || !(decoded.startsWith("/") || decoded.startsWith("~/") || reWinDrive.matches(decoded))) return null
    return decoded + anchor
}

private val reBlobRoute = Regex("^/blob/[A-Za-z0-9._-]+$")
private val reWinAbsPath = Regex("^[A-Za-z]:[/\\\\].*")

/** A `/blob/<id>` content-addressed image route (mirrors `native/host/src/md/links.rs::blob_route`). */
fun blobImageRoute(raw: String): String? {
    val clean = raw.trim().substringBefore('#').substringBefore('?')
    if (!reBlobRoute.matches(clean)) return null
    val id = clean.removePrefix("/blob/")
    if (id.isEmpty() || id == "." || id == ".." || id.contains("..")) return null
    return clean
}

/** A hub-served inline image route allowed in chat markdown (`![alt](/s/...)` or `![alt](/blob/...)`). */
fun inlineImageRoute(raw: String): String? {
    val trimmed = raw.trim()
    val dest = if (trimmed.startsWith("<") && trimmed.indexOf('>', 1) > 0) {
        trimmed.substring(1, trimmed.indexOf('>', 1))
    } else {
        trimmed.substringBefore(' ').removePrefix("<").removeSuffix(">")
    }
    return FileFetch.shareRoute(dest) ?: blobImageRoute(dest)
}

/** Whether `raw` is an absolute or self-rooted path (mirrors `web/src/md.ts::isAbsoluteOrSelfRootedPath`). */
fun isAbsoluteOrSelfRootedPath(raw: String): Boolean {
    val t = raw.trim()
    if (t.isEmpty()) return false
    if (FileFetch.shareRoute(t) != null || fileUrlPath(t) != null || sandboxUrlPath(t) != null) return true
    if (t.startsWith("backplane://")) return true
    if ((t.startsWith("/") && !t.startsWith("//")) || t.startsWith("~/")) return true
    return reWinAbsPath.matches(t) || t.startsWith("\\\\")
}

/** A segment produced when splitting inline hub-served images (`![alt](/s/...)` or `![alt](/blob/...)`) out of a paragraph. */
data class InlineHubSegment(val isImage: Boolean, val alt: String, val value: String)

/** Splits a paragraph into text segments and inline hub-served images (`![alt](/s/...)` or `![alt](/blob/...)`), skipping inline code spans. */
fun splitInlineHubImages(text: String): List<InlineHubSegment> {
    val out = ArrayList<InlineHubSegment>()
    val plain = StringBuilder()
    fun flush() {
        val t = plain.toString().trim()
        if (t.isNotEmpty()) out += InlineHubSegment(false, "", t)
        plain.setLength(0)
    }
    var i = 0
    while (i < text.length) {
        val c = text[i]
        if (c == '\\' && i + 1 < text.length) {
            plain.append(c).append(text[i + 1]); i += 2; continue
        }
        if (c == '`') {
            var n = 0; while (i + n < text.length && text[i + n] == '`') n++
            val tick = "`".repeat(n)
            val e = text.indexOf(tick, i + n)
            if (e > 0) {
                plain.append(text, i, e + n); i = e + n; continue
            }
            plain.append(tick); i += n; continue
        }
        if (c == '!' && text.startsWith("![", i)) {
            var d = 0; var j = i + 1; var close = -1
            while (j < text.length) {
                if (text[j] == '\\') { j += 2; continue }
                if (text[j] == '[') d++ else if (text[j] == ']') { d--; if (d == 0) { close = j; break } }
                j++
            }
            if (close > 0 && close + 1 < text.length && text[close + 1] == '(') {
                var pd = 0; var k = close + 1; var end = -1
                while (k < text.length) {
                    if (text[k] == '(') pd++ else if (text[k] == ')') { pd--; if (pd == 0) { end = k; break } }
                    k++
                }
                if (end > 0) {
                    val rawDest = text.substring(close + 2, end)
                    val route = inlineImageRoute(rawDest)
                    if (route != null) {
                        val alt = text.substring(i + 2, close)
                        flush()
                        out += InlineHubSegment(true, alt, route)
                        i = end + 1; continue
                    }
                }
            }
        }
        plain.append(c); i++
    }
    flush()
    return out
}

/** Converts a markdown link destination into a link target (`bppath:` for `file://`, `sandbox:/`, and hub paths, otherwise the URL).
 *  When [allowRelativePaths] is false (bots / unbound chats), bare relative paths return null so they stay plain text. */
fun linkTargetUrl(raw: String, allowRelativePaths: Boolean = true): String? {
    val trimmed = raw.trim()
    val url = if (trimmed.startsWith("<") && trimmed.indexOf('>', 1) > 0) {
        trimmed.substring(1, trimmed.indexOf('>', 1))
    } else {
        trimmed.substringBefore(' ').removePrefix("<").removeSuffix(">")
    }
    (fileUrlPath(url) ?: sandboxUrlPath(url))?.let { return pathLink(it) }
    FileFetch.shareRoute(url)?.let { return pathLink(it) }
    if (isPathText(url)) {
        if (!allowRelativePaths && !isAbsoluteOrSelfRootedPath(url)) return null
        return pathLink(url)
    }
    val isWinDrivePath = reWinAbsPath.matches(url) || url.startsWith("\\\\")
    val lower = url.lowercase()
    if (url.startsWith("#") || lower.startsWith("javascript:") || lower.startsWith("data:") || lower.startsWith("vbscript:")) return null
    val hasNonPathScheme = !isWinDrivePath && reUrlScheme.matches(url) &&
        (url.startsWith("tel:", ignoreCase = true) || !reLineColon.matches(url))
    if (url.isNotEmpty() && !url.startsWith("//") && !hasNonPathScheme) {
        if (!allowRelativePaths && !isAbsoluteOrSelfRootedPath(url)) return null
        var rest = url
        var anchor = ""
        val hash = rest.indexOf('#')
        if (hash >= 0) {
            val frag = rest.substring(hash + 1)
            rest = rest.substring(0, hash)
            if (reLineFrag.matches(frag)) anchor = "#$frag"
        }
        val q = rest.indexOf('?')
        if (q >= 0) rest = rest.substring(0, q)
        val decoded = decodePercent(rest)
        if (decoded.isNotEmpty() && !decoded.contains('\u0000')) return pathLink(decoded + anchor)
    }
    return url
}

private fun boundary(s: String, i: Int) = i == 0 || s[i - 1].isWhitespace() || s[i - 1] in "([{<\"'`,;:"

/** The email, phone number or path that starts at s[i]. Web addresses are [webLink]'s. */
fun autoLink(s: String, i: Int, allowRelativePaths: Boolean = true): LinkHit? {
    if (i >= s.length || !boundary(s, i)) return null
    val c = s[i]
    if (!(c.isLetterOrDigit() || c in "+(/.~_@")) return null
    var e = i; while (e < s.length && !s[e].isWhitespace() && e - i < 300) e++
    var tok = s.substring(i, e)
    while (tok.isNotEmpty() && tok.last() in ".,;:!?)]}>'\"*`") {
        if (tok.last() == ')' && tok.count { it == '(' } >= tok.count { it == ')' }) break
        tok = tok.dropLast(1)
    }
    if (tok.isNotEmpty()) {
        if (reEmail.matches(tok)) return LinkHit(i + tok.length, "mailto:$tok")
        if (isPathText(tok) && (allowRelativePaths || isAbsoluteOrSelfRootedPath(tok))) return LinkHit(i + tok.length, pathLink(tok))
    }
    if (c == '+' || c == '(' || c.isDigit()) {
        val m = rePhone.find(s.substring(i, minOf(s.length, i + 24)))
        if (m != null) {
            val digits = m.value.filter { it.isDigit() }
            if (digits.length in 7..15) return LinkHit(i + m.value.length, "tel:" + (if (c == '+') "+" else "") + digits)
        }
    }
    return null
}

/** An http(s)://, backplane://, file://, or sandbox:/ address that starts at s[i] (trailing marks and an unmatched ) stay out). */
fun webLink(s: String, i: Int): LinkHit? {
    if (i > 0 && s[i - 1].isLetterOrDigit()) return null
    val isFile = s.startsWith("file://", i, ignoreCase = true)
    val isSandbox = s.startsWith("sandbox:/", i, ignoreCase = true)
    val isWeb = s.startsWith("http://", i, ignoreCase = true) || s.startsWith("https://", i, ignoreCase = true)
    val isBp = s.startsWith("backplane://", i)
    if (!(isFile || isSandbox || isWeb || isBp)) return null
    var e = i; while (e < s.length && !s[e].isWhitespace() && s[e] !in "<>\"'") e++
    while (e > i && s[e - 1] in ".,;:!?)]}*_") { if (s[e - 1] == ')' && s.substring(i, e).count { it == '(' } >= s.substring(i, e).count { it == ')' }) break; e-- }
    val raw = s.substring(i, e)
    if (isFile) return fileUrlPath(raw)?.let { LinkHit(e, pathLink(it)) }
    if (isSandbox) return sandboxUrlPath(raw)?.let { LinkHit(e, pathLink(it)) }
    return LinkHit(e, raw)
}

/** Plain text cut into runs (text, link or null): a message that is not Markdown (a user's, a room post). */
fun linkRuns(text: String, allowRelativePaths: Boolean = true): List<Pair<String, String?>> {
    val out = ArrayList<Pair<String, String?>>(); val plain = StringBuilder(); var i = 0
    fun flush() { if (plain.isNotEmpty()) { out += plain.toString() to null; plain.setLength(0) } }
    while (i < text.length) {
        val h = webLink(text, i) ?: autoLink(text, i, allowRelativePaths)
        if (h != null) { flush(); out += text.substring(i, h.end) to h.url; i = h.end; continue }
        plain.append(text[i]); i++
    }
    flush(); return out
}

/**
 * Where a mailroom push card's button goes: true for an address outside Backplane (a pull request, a release: the system opens it), false for what the
 * hub resolves (`backplane://thread/…`, `backplane://room/…`, a path, `file://…`: its link.resolve). The hub knows only its own addresses, so a pull
 * request sent there answered "That link does not open here." The iOS app's DataLinkGrammar.swift `dPushLinkIsWeb` is the same rule.
 */
fun pushLinkIsWeb(url: String): Boolean = url.trim().lowercase().let { it.startsWith("https://") || it.startsWith("http://") || it.startsWith("mailto:") }
