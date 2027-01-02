package dev.backplane.mobile

import androidx.compose.ui.graphics.asAndroidBitmap

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

// A message's Markdown for the data/1 app, as the desktop draws it (native/gpui/src/screens/md.rs): headings, bold, italic, strike, inline code,
// fenced code with Copy, bullet, numbered and to-do lists, quotes, tables that scroll sideways, links (backplane://thread/<id> opens the thread), images, rules.
// A reply that is still arriving is parsed again as it grows: whatever is not closed yet (a fence, a **, a table's separator) shows as it stands.
// Parsed blocks and styled text are cached by their source text, so a message that did not change costs nothing to draw again.
sealed interface MdBlock {
    data class P(val text: String) : MdBlock
    data class H(val level: Int, val text: String) : MdBlock
    /** task: -1 not a to-do, 0 open, 1 done */
    data class Li(val depth: Int, val marker: String, val task: Int, val text: String) : MdBlock
    data class Code(val lang: String, val text: String) : MdBlock
    data class Quote(val blocks: List<MdBlock>) : MdBlock
    /** aligns: 0 left, 1 centre, 2 right */
    data class Table(val head: List<String>, val aligns: List<Int>, val rows: List<List<String>>) : MdBlock
    data class Img(val alt: String, val url: String) : MdBlock
    object Rule : MdBlock
}

private val reHead = Regex("^(#{1,6})\\s+(.*?)(\\s+#+)?$")
private val reRule = Regex("^([-*_])(\\s*\\1){2,}$")
private val reItem = Regex("^(\\s*)([-*+]|\\d{1,9}[.)])\\s+(.*)$")
private val reTask = Regex("^\\[([ xX])]\\s+(.*)$")
private val reSep = Regex("^\\|?\\s*:?-+:?\\s*(\\|\\s*:?-+:?\\s*)*\\|?$")
private val reImg = Regex("^!\\[([^\\]]*)]\\(\\s*<?([^)\\s>]+)>?(\\s+\"[^\"]*\")?\\s*\\)$")

private fun isFence(t: String) = t.startsWith("```") || t.startsWith("~~~")
private fun indentOf(l: String): Int { var n = 0; for (c in l) { if (c == ' ') n++ else if (c == '\t') n += 4 else break }; return n }
private fun startsBlock(l: String, next: String?): Boolean {
    val t = l.trim()
    return t.isEmpty() || isFence(t) || reHead.matches(t) || reRule.matches(t) || reItem.matches(l) || t.startsWith(">") || reImg.matches(t) ||
        (t.contains('|') && next != null && reSep.matches(next.trim()) && next.contains('-'))
}

fun splitCells(row: String): List<String> {
    var t = row.trim(); if (t.startsWith("|")) t = t.substring(1); if (t.endsWith("|") && !t.endsWith("\\|")) t = t.dropLast(1)
    val out = ArrayList<String>(); val b = StringBuilder(); var i = 0; var tick = false
    while (i < t.length) {
        val c = t[i]
        if (c == '\\' && i + 1 < t.length && t[i + 1] == '|') { b.append('|'); i += 2; continue }
        if (c == '`') tick = !tick
        if (c == '|' && !tick) { out += b.toString().trim(); b.setLength(0) } else b.append(c)
        i++
    }
    out += b.toString().trim(); return out
}

/** [soft]: a file's Markdown, where a paragraph's single newlines are spaces (a line ending in two spaces or `\` still breaks); a message keeps its newlines. */
private fun parse(lines: List<String>, soft: Boolean = false): List<MdBlock> {
    val out = ArrayList<MdBlock>(); var i = 0
    while (i < lines.size) {
        val l = lines[i]; val t = l.trim()
        if (t.isEmpty()) { i++; continue }
        if (isFence(t)) {
            val mark = t.take(3); val lang = t.drop(3).trim().takeWhile { !it.isWhitespace() }
            val ind = indentOf(l); val b = ArrayList<String>(); i++
            while (i < lines.size && !lines[i].trim().startsWith(mark)) { b += lines[i].let { s -> var k = 0; while (k < ind && k < s.length && s[k] == ' ') k++; s.substring(k) }; i++ }
            i++; out += MdBlock.Code(lang, b.joinToString("\n")); continue
        }
        val h = reHead.find(t)
        if (h != null) { out += MdBlock.H(h.groupValues[1].length, h.groupValues[2]); i++; continue }
        if (reRule.matches(t)) { out += MdBlock.Rule; i++; continue }
        if (t.startsWith(">")) {
            val q = ArrayList<String>()
            while (i < lines.size && lines[i].trim().startsWith(">")) { q += lines[i].trim().removePrefix(">").removePrefix(" "); i++ }
            out += MdBlock.Quote(parse(q, soft)); continue
        }
        val m = reItem.find(l)
        if (m != null) {
            var body = m.groupValues[3]; var task = -1
            reTask.find(body)?.let { task = if (it.groupValues[1] == " ") 0 else 1; body = it.groupValues[2] }
            val mk = m.groupValues[2]; val depth = (indentOf(l) / 2).coerceAtMost(6); i++
            val sb = StringBuilder(body)
            while (i < lines.size && lines[i].isNotBlank() && indentOf(lines[i]) >= indentOf(l) + 2 && !reItem.matches(lines[i]) && !isFence(lines[i].trim())) { sb.append(if (soft) ' ' else '\n').append(lines[i].trim()); i++ }
            out += MdBlock.Li(depth, if (mk[0].isDigit()) mk else "•", task, sb.toString()); continue
        }
        if (t.contains('|') && i + 1 < lines.size && reSep.matches(lines[i + 1].trim()) && lines[i + 1].contains('-')) {
            val head = splitCells(t)
            val aligns = splitCells(lines[i + 1]).map { c -> if (c.startsWith(":") && c.endsWith(":")) 1 else if (c.endsWith(":")) 2 else 0 }
            i += 2; val rows = ArrayList<List<String>>()
            while (i < lines.size && lines[i].isNotBlank() && lines[i].contains('|')) { rows += splitCells(lines[i]); i++ }
            out += MdBlock.Table(head, aligns, rows); continue
        }
        val im = reImg.find(t)
        if (im != null) { out += MdBlock.Img(im.groupValues[1], inlineImageRoute(im.groupValues[2]) ?: im.groupValues[2]); i++; continue }
        val para = StringBuilder(l.trimEnd()); var hard = l.endsWith("  "); i++
        while (i < lines.size && !startsBlock(lines[i], lines.getOrNull(i + 1))) { val lb = !soft || hard || para.endsWith('\\'); if (soft && para.endsWith('\\')) para.setLength(para.length - 1); para.append(if (lb) '\n' else ' ').append(if (soft) lines[i].trim() else lines[i].trimEnd()); hard = lines[i].endsWith("  "); i++ }
        val joined = para.toString()
        val parts = splitInlineHubImages(joined)
        if (parts.any { it.isImage }) {
            for (part in parts) {
                out += if (part.isImage) MdBlock.Img(part.alt, part.value) else MdBlock.P(part.value)
            }
        } else {
            out += MdBlock.P(joined)
        }
    }
    return out
}

private val blockCache = LruCache<String, List<MdBlock>>(512)
fun mdBlocks(src: String, soft: Boolean = false): List<MdBlock> {
    val key = if (soft) "\u0001" + src else src
    blockCache.get(key)?.let { return it }
    return parse(src.replace("\r\n", "\n").split('\n'), soft).also { blockCache.put(key, it) }
}

/** The link a tap follows (DataLinks.kt): web addresses, emails and phone numbers go to the system; a backplane:// link or a path is asked of the hub and opens its screen here, or says why not. */
object MdLinks {
    var ctx: android.content.Context? = null
    /** fallback thread when an un-scoped caller invokes open(url) directly */
    var thread: String = ""
    fun open(url: String, thread: String = this.thread, project: String = "", basePath: String = "") {
        val c = ctx
        val scheme = url.substringBefore(':', "").lowercase()
        when {
            url.startsWith(PATH_SCHEME) || scheme == "backplane" || scheme == BuildConfig.URL_SCHEME.lowercase() || scheme == "file" || scheme == "sandbox" ->
                DataClient.openLink(url, thread, project, basePath)
            scheme == "http" || scheme == "https" || scheme == "mailto" -> c?.let { runCatching { it.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)) } }
            scheme == "tel" -> c?.let { runCatching { it.startActivity(android.content.Intent(android.content.Intent.ACTION_DIAL, android.net.Uri.parse(url)).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)) } }
        }
    }
}

class MdPalette(val text: Color, val code: Color, val codeBg: Color, val link: Color, val dark: Boolean)

private val inlineCache = LruCache<String, AnnotatedString>(1024)
fun mdInline(s: String, p: MdPalette, allowRelativePaths: Boolean = true): AnnotatedString {
    val key = (if (p.dark) "d" else "l") + (if (allowRelativePaths) "R" else "r") + p.code.value.toString() + "\u0000" + s
    inlineCache.get(key)?.let { return it }
    return buildAnnotatedString { inl(s, p, 0, allowRelativePaths = allowRelativePaths) }.also { inlineCache.put(key, it) }
}

/** What an inline run's code spans carry: the copy buttons placed after them (Copyable.kt), each an inline content `cp<i>` of [pieces]. */
private class InlCopy(val look: CopyLookup, val run: Boolean) { val pieces = ArrayList<CopyPiece>(); val locations = ArrayList<String>() }
class MdRun(val text: AnnotatedString, val pieces: List<CopyPiece>, val run: Boolean, val locations: List<String> = emptyList())
private val runCache = LruCache<String, MdRun>(1024)
/** An inline run with a copy button after each code span [look] names (and Run in terminal after a command, with [run]). */
fun mdInlineCopy(s: String, p: MdPalette, look: CopyLookup, run: Boolean, allowRelativePaths: Boolean = true): MdRun {
    val key = (if (p.dark) "d" else "l") + (if (run) "r" else "-") + (if (allowRelativePaths) "R" else "n") + p.code.value.toString() + "\u0000" + look.key + "\u0000" + s
    runCache.get(key)?.let { return it }
    val cx = InlCopy(look, run)
    val t = buildAnnotatedString { inl(s, p, 0, cx, allowRelativePaths = allowRelativePaths) }
    return MdRun(t, cx.pieces, run, cx.locations).also { runCache.put(key, it) }
}
/** The inline buttons of a run: a copy button after each code span to copy, Run in terminal beside it for a command. */
@Composable
fun mdInlineContent(r: MdRun, chat: ChatTerm?): Map<String, androidx.compose.foundation.text.InlineTextContent> =
    r.pieces.withIndex().associate { (i, piece) ->
        val both = piece.cmd && r.run
        "cp$i" to androidx.compose.foundation.text.InlineTextContent(androidx.compose.ui.text.Placeholder(if (both) 42.sp else 21.sp, 17.sp, androidx.compose.ui.text.PlaceholderVerticalAlign.TextCenter)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                CopyButton(piece.text, tag = "md.inline.copy", size = 13)
                if (both && chat != null) RunButton(piece.text, chat::run, tag = "md.inline.run", size = 13)
            }
        }
    } + r.locations.withIndex().associate { (i, path) ->
        "editor$i" to androidx.compose.foundation.text.InlineTextContent(androidx.compose.ui.text.Placeholder(23.sp, 18.sp, androidx.compose.ui.text.PlaceholderVerticalAlign.TextCenter)) {
            val thread = LocalEditorThread.current
            if (thread.isNotEmpty()) EditorMenu(thread, path, link = true, compact = true)
        }
    }

private fun AnnotatedString.Builder.link(url: String, p: MdPalette, body: AnnotatedString.Builder.() -> Unit) {
    // a thread, project, room or bot is a pill: its name on the link colour's tint
    val pill = refKind(url).isNotEmpty()
    withLink(LinkAnnotation.Url(url, TextLinkStyles(if (pill) SpanStyle(color = p.link, background = p.link.copy(alpha = .14f)) else SpanStyle(color = p.link, textDecoration = TextDecoration.Underline)))) { body() }
}

private fun AnnotatedString.Builder.inl(s: String, p: MdPalette, depth: Int, cx: InlCopy? = null, inLink: Boolean = false, allowRelativePaths: Boolean = true) {
    var i = 0
    while (i < s.length) {
        val c = s[i]
        if (depth > 8) { append(s.substring(i)); return }
        // a backslash makes the next punctuation plain
        if (c == '\\' && i + 1 < s.length && s[i + 1] in "\\`*_{}[]()#+-.!|~<>") { append(s[i + 1]); i += 2; continue }
        if (c == '`') {
            var n = 0; while (i + n < s.length && s[i + n] == '`') n++
            val tick = "`".repeat(n); val e = s.indexOf(tick, i + n)
            if (e > 0) {
                val inner = s.substring(i + n, e).trim('`').let { if (it.startsWith(" ") && it.endsWith(" ") && it.isNotBlank()) it.trim() else it }
                val code: AnnotatedString.Builder.() -> Unit = { withStyle(SpanStyle(fontFamily = BpMono, color = p.code, background = p.codeBg, fontSize = 12.5.sp)) { append(inner) } }
                if (inLink) {
                    code()
                } else {
                    val codeTarget = webLink(inner, 0)?.takeIf {
                        it.end == inner.length && it.url != "http://" && it.url != "https://" && !it.url.startsWith("http:///") && !it.url.startsWith("https:///")
                    }?.url
                        ?: (fileUrlPath(inner) ?: sandboxUrlPath(inner))?.let { pathLink(it) }
                        ?: if (isPathText(inner) && (allowRelativePaths || isAbsoluteOrSelfRootedPath(inner))) pathLink(inner) else null
                    if (codeTarget != null) {
                        link(codeTarget, p) { code() }
                        cx?.let {
                            val piece = it.look.inline(inner) ?: CopyPiece(inner, false)
                            appendInlineContent("cp${it.pieces.size}", " "); it.pieces.add(piece)
                        }
                    } else {
                        withLink(LinkAnnotation.Clickable("copy:$inner", TextLinkStyles(SpanStyle(color = p.code, background = p.codeBg))) {
                            MdLinks.ctx?.let { c -> copyToClipboard(c, inner); DataClient.say(Msg.android_copied) }
                        }) { code() }
                        cx?.look?.inline(inner)?.let { piece -> appendInlineContent("cp${cx.pieces.size}", " "); cx.pieces.add(piece) }
                    }
                }
                i = e + n; continue
            }
            append(tick); i += n; continue
        }
        if (c == '!' && s.startsWith("![", i) || c == '[') {
            val st = if (c == '!') i + 1 else i
            var d = 0; var j = st; var close = -1
            while (j < s.length) { if (s[j] == '\\') { j += 2; continue }; if (s[j] == '[') d++ else if (s[j] == ']') { d--; if (d == 0) { close = j; break } }; j++ }
            if (close > 0 && close + 1 < s.length && s[close + 1] == '(') {
                var pd = 0; var k = close + 1; var end = -1
                while (k < s.length) { if (s[k] == '(') pd++ else if (s[k] == ')') { pd--; if (pd == 0) { end = k; break } }; k++ }
                if (end > 0) {
                    val rawDest = s.substring(close + 2, end)
                    val url = linkTargetUrl(rawDest, allowRelativePaths)
                    val label = s.substring(st + 1, close)
                    if (url != null) {
                        link(url, p) { if (c == '!') append(label.ifEmpty { url }) else inl(label, p, depth + 1, cx, true, allowRelativePaths) }
                        if (c != '!' && cx != null && rawDest.trim().removePrefix("<").startsWith("file://", true)) {
                            pathOf(url)?.let { path ->
                                appendInlineContent("editor${cx.locations.size}", " ")
                                cx.locations.add(path)
                            }
                        }
                    } else {
                        if (c == '!') append(label.ifEmpty { rawDest.trim() }) else inl(label, p, depth + 1, cx, inLink, allowRelativePaths)
                    }
                    i = end + 1; continue
                }
            }
        }
        val wl = webLink(s, i)
        if (wl != null) { val url = wl.url; link(url, p) { append(url) }; i = wl.end; continue }
        if ((c == '*' || c == '_') && s.startsWith("$c$c", i) && i + 2 < s.length && !s[i + 2].isWhitespace() && (c == '*' || i == 0 || !s[i - 1].isLetterOrDigit())) {
            val tok = "$c$c"; var e = s.indexOf(tok, i + 2)
            while (e > 0 && s[e - 1].isWhitespace()) e = s.indexOf(tok, e + 2)
            while (e > 0 && e + 2 < s.length && s[e + 2] == c) e++
            if (e > i + 2) { withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { inl(s.substring(i + 2, e), p, depth + 1, cx, inLink, allowRelativePaths) }; i = e + 2; continue }
        }
        if (c == '~' && s.startsWith("~~", i) && i + 2 < s.length && !s[i + 2].isWhitespace()) {
            val e = s.indexOf("~~", i + 2)
            if (e > i + 2) { withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) { inl(s.substring(i + 2, e), p, depth + 1, cx, inLink, allowRelativePaths) }; i = e + 2; continue }
        }
        if ((c == '*' || c == '_') && i + 1 < s.length && !s[i + 1].isWhitespace() && s[i + 1] != c && (c == '*' || i == 0 || !s[i - 1].isLetterOrDigit())) {
            var j = i + 1; var e = -1
            while (j < s.length) {
                if (s[j] == '\\') { j += 2; continue }
                if (s[j] == '`') { val q = s.indexOf('`', j + 1); if (q > 0) { j = q + 1; continue } }
                if (s[j] == c) { if (j + 1 < s.length && s[j + 1] == c) { j += 2; continue }; if (!s[j - 1].isWhitespace() && (c == '*' || j + 1 == s.length || !s[j + 1].isLetterOrDigit())) { e = j; break } }
                j++
            }
            if (e > i + 1) { withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { inl(s.substring(i + 1, e), p, depth + 1, cx, inLink, allowRelativePaths) }; i = e + 1; continue }
        }
        // emails, phone numbers and file paths in running text
        val al = autoLink(s, i, allowRelativePaths)
        if (al != null) {
            val t = s.substring(i, al.end); link(al.url, p) { append(t) }
            if (cx != null && al.url.startsWith(PATH_SCHEME)) {
                appendInlineContent("cp${cx.pieces.size}", " "); cx.pieces.add(CopyPiece(pathOf(al.url) ?: t, false))
            }
            i = al.end; continue
        }
        append(c); i++
    }
}

private object MdPics {
    val cache = object : LruCache<String, ImageBitmap>(12 shl 20) {
        override fun sizeOf(key: String, value: ImageBitmap) = value.width * value.height * 4
    }
    val http = okhttp3.OkHttpClient()
    suspend fun load(url: String, tid: String?): ImageBitmap? {
        cache.get(url)?.let { return it }
        val bytes = withContext(Dispatchers.IO) {
            val hubRoute = inlineImageRoute(url)
            when {
                hubRoute != null -> {
                    val l = DataClient.link
                    val u = l?.let { Pairing.http(it, hubRoute, "", token = false) }
                    if (u == null) null else runCatching {
                        val rb = okhttp3.Request.Builder().url(u)
                        if (hubRoute.startsWith("/blob/")) {
                            Pairing.token(l)?.takeIf { it.isNotEmpty() }?.let { rb.header("Authorization", "Bearer $it") }
                        }
                        http.newCall(rb.build()).execute().use { r -> if (r.isSuccessful) r.body?.bytes() else null }
                    }.getOrNull()
                }
                url.startsWith("http://") || url.startsWith("https://") ->
                    runCatching { http.newCall(okhttp3.Request.Builder().url(url).build()).execute().use { r -> if (r.isSuccessful) r.body?.bytes() else null } }.getOrNull()
                tid != null && isHubFileImagePath(url) -> DataClient.fileBytes(tid, url)
                else -> null
            }
        } ?: return null
        val bmp = PictureDecode.bitmap(bytes, PictureDecode.PREVIEW) ?: return null
        cache.put(url, bmp); return bmp
    }
}

internal fun isHubFileImagePath(url: String): Boolean {
    if (url.startsWith("http://") || url.startsWith("https://")) return false
    return url.startsWith("/") || url.startsWith("\\\\") ||
        (url.length >= 3 && ((url[0] in 'A'..'Z') || (url[0] in 'a'..'z')) && url[1] == ':' && (url[2] == '/' || url[2] == '\\'))
}

private fun heading(level: Int) = when (level) { 1 -> 18; 2 -> 16; 3 -> 14 else -> 13 }

// Replacing the annotated text can dispose Compose's link node between down and up.
// Keep the touched layout (including inline buttons) until its children have handled up.
internal class MarkdownFrame(val blocks: List<MdBlock>, val copy: CopyLookup)

internal class MarkdownPress {
    private var held by mutableStateOf<MarkdownFrame?>(null)
    fun down(frame: MarkdownFrame) { held = frame }
    fun visible(latest: MarkdownFrame) = held ?: latest
    fun release() { held = null }
}

/** A message's Markdown. `thread` lets a picture at a path on the hub's machine load. Everything in it can be selected. */
@Composable
/** [mono]: the whole message in the mono face at [fontSize] (a tool's or the hub's note); else prose is the system face a size up, code staying mono. */
fun MdText(src: String, modifier: Modifier = Modifier, thread: String? = null, copy: CopyLookup = CopyLookup(null), color: Color = MaterialTheme.colorScheme.onSurface, fontSize: Int = 13, mono: Boolean = false, soft: Boolean = false, allowRelativePaths: Boolean = true, fillWidth: Boolean = true, project: String = "", basePath: String = "", links: List<DNamedLink> = emptyList(), images: List<String> = emptyList()) {
    val dcs = MaterialTheme.colorScheme
    val ctx = LocalContext.current
    val resolvedThread = thread?.takeIf { it.isNotEmpty() } ?: if (project.isNotEmpty()) "project-home-$project" else ""
    SideEffect {
        MdLinks.ctx = ctx.applicationContext
        if (resolvedThread.isNotEmpty()) MdLinks.thread = resolvedThread
    }
    val uriHandler = remember(ctx, resolvedThread, project, basePath) {
        object : UriHandler {
            override fun openUri(uri: String) {
                MdLinks.ctx = ctx.applicationContext
                MdLinks.open(uri, thread = resolvedThread, project = project, basePath = basePath)
            }
        }
    }
    val dark = dcs.background.red < .5f
    val pal = remember(dcs, dark, color) { MdPalette(color, color, dcs.surfaceContainerHigh, dcs.primary, dark) }
    val named = remember(src, links, images, soft) { if (soft) src else nameLinks(src, links, images, refWords) }
    val display = streamed(named)
    val blocks = remember(display, soft) { mdBlocks(display, soft) }
    val chat = LocalChatTerm.current?.takeIf { DataClient.has("termChat") }
    val press = remember(resolvedThread, project, basePath) { MarkdownPress() }
    val current = MarkdownFrame(blocks, copy)
    val latest by rememberUpdatedState(current)
    val frame = press.visible(current)
    val observe = Modifier.pointerInput(press) {
        awaitEachGesture {
            awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            press.down(latest)
            try {
                do {
                    val event = awaitPointerEvent(PointerEventPass.Final)
                } while (event.changes.any { it.pressed } &&
                    event.changes.none { it.isConsumed && it.position != it.previousPosition })
            } finally {
                press.release()
            }
        }
    }
    CompositionLocalProvider(LocalUriHandler provides uriHandler) {
        SelectionContainer(modifier = observe) { MdBlocks(frame.blocks, pal, resolvedThread.ifEmpty { null }, modifier, frame.copy, chat, fontSize, mono, allowRelativePaths, fillWidth) }
    }
}

@Composable
private fun MdBlocks(blocks: List<MdBlock>, pal: MdPalette, tid: String?, modifier: Modifier = Modifier, copy: CopyLookup = CopyLookup(null), chat: ChatTerm? = null, fontSize0: Int = 13, mono: Boolean = false, allowRelativePaths: Boolean = true, fillWidth: Boolean = true) {
    val dcs = MaterialTheme.colorScheme
    // prose in the system face a size up, its line height scaled the same; code spans and blocks keep the mono face
    val face = if (mono) BpMono else BpUi
    val up = if (mono) 0 else 1
    val fontSize = fontSize0 + up
    val lh = ((fontSize0 + 6) * fontSize / fontSize0.toFloat()).sp
    Column(if (fillWidth) modifier.fillMaxWidth() else modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        blocks.forEachIndexed { idx, b ->
            key(idx) {
                when (b) {
                    is MdBlock.P -> { val r = mdInlineCopy(b.text, pal, copy, chat != null, allowRelativePaths); Text(streamed(r.text), color = pal.text, fontSize = fontSize.sp, lineHeight = lh, fontFamily = face, inlineContent = mdInlineContent(r, chat)) }
                    is MdBlock.H -> { val r = mdInlineCopy(b.text, pal, copy, chat != null, allowRelativePaths); Text(streamed(r.text), Modifier.padding(top = 4.dp), color = pal.text, fontSize = (heading(b.level) + up).sp, lineHeight = (heading(b.level) + up + 7).sp, fontWeight = FontWeight.Bold, fontFamily = face, inlineContent = mdInlineContent(r, chat)) }
                    is MdBlock.Li -> Row(Modifier.padding(start = (b.depth * 14).dp)) {
                        if (b.task >= 0) Box(Modifier.padding(top = 3.dp, end = 8.dp).size(13.dp).border(BorderStroke(1.dp, if (b.task == 1) dcs.primary else dcs.outline)).background(if (b.task == 1) dcs.primary else Color.Transparent), contentAlignment = Alignment.Center) {
                            if (b.task == 1) Text("✓", color = dcs.onPrimary, fontSize = 10.sp, lineHeight = 10.sp, fontWeight = FontWeight.Bold)
                        } else Text(streamed(b.marker), Modifier.widthIn(min = 18.dp).padding(end = 4.dp), color = dcs.onSurfaceVariant, fontSize = fontSize.sp, lineHeight = lh, fontFamily = face)
                        val r = mdInlineCopy(b.text, pal, copy, chat != null, allowRelativePaths)
                        Text(streamed(r.text), color = if (b.task == 1) dcs.onSurfaceVariant else pal.text, fontSize = fontSize.sp, lineHeight = lh, fontFamily = face,
                            textDecoration = if (b.task == 1) TextDecoration.LineThrough else null, inlineContent = mdInlineContent(r, chat))
                    }
                    is MdBlock.Code -> CodeBlock(b, copy.blockCmd(b.text, b.lang), chat)
                    is MdBlock.Quote -> Row(Modifier.height(IntrinsicSize.Min)) {
                        Box(Modifier.width(2.dp).fillMaxHeight().background(dcs.outline)); Spacer(Modifier.width(10.dp))
                        MdBlocks(b.blocks, pal, tid, copy = copy, chat = chat, fontSize0 = fontSize0, mono = mono, allowRelativePaths = allowRelativePaths)
                    }
                    is MdBlock.Table -> TableBlock(b, pal, face, if (mono) 12 else 13, allowRelativePaths)
                    is MdBlock.Img -> ImageBlock(b, tid)
                    MdBlock.Rule -> Box(Modifier.fillMaxWidth().height(1.dp).background(dcs.outlineVariant))
                }
            }
        }
    }
}

@Composable
private fun CodeBlock(b: MdBlock.Code, cmd: Boolean, chat: ChatTerm?) {
    val dcs = MaterialTheme.colorScheme
    Column(Modifier.fillMaxWidth().clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)) {
        // the block's bar: its language, Run in terminal for a command, and Copy (always there: a touch screen has no hover)
        Row(Modifier.fillMaxWidth().padding(start = 10.dp, end = 4.dp, top = 2.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(streamed(b.lang), Modifier.weight(1f), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp)
            if (cmd && chat != null) RunButton(b.text, chat::run, word = true, tag = "md.run")
            CopyButton(b.text, word = true, tag = "md.copy")
        }
        Text(streamed(b.text), Modifier.horizontalScroll(rememberScrollState()).padding(start = 10.dp, end = 10.dp, bottom = 10.dp), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp, lineHeight = 17.sp, softWrap = false)
    }
}

@Composable
private fun TableBlock(b: MdBlock.Table, pal: MdPalette, face: androidx.compose.ui.text.font.FontFamily = BpMono, size: Int = 12, allowRelativePaths: Boolean = true) {
    val dcs = MaterialTheme.colorScheme
    val cols = maxOf(b.head.size, b.rows.maxOfOrNull { it.size } ?: 0)
    Row(Modifier.clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).horizontalScroll(rememberScrollState()).testTag("md.table")) {
        for (c in 0 until cols) {
            Column(Modifier.width(IntrinsicSize.Max)) {
                fun al(): TextAlign = when (b.aligns.getOrNull(c)) { 1 -> TextAlign.Center; 2 -> TextAlign.End; else -> TextAlign.Start }
                Text(mdInline(b.head.getOrElse(c) { "" }, pal, allowRelativePaths), Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 10.dp, vertical = 6.dp), color = dcs.onSurface, fontFamily = face, fontSize = size.sp, fontWeight = FontWeight.Bold, softWrap = false, textAlign = al())
                b.rows.forEach { r -> Text(mdInline(r.getOrElse(c) { "" }, pal, allowRelativePaths), Modifier.fillMaxWidth().border(BorderStroke(.5.dp, dcs.outlineVariant)).padding(horizontal = 10.dp, vertical = 6.dp), color = dcs.onSurface, fontFamily = face, fontSize = size.sp, softWrap = false, textAlign = al()) }
            }
        }
    }
}

@Composable
private fun ImageBlock(b: MdBlock.Img, tid: String?) {
    val dcs = MaterialTheme.colorScheme
    var bmp by remember(b.url) { mutableStateOf(MdPics.cache.get(b.url)) }
    var failed by remember(b.url) { mutableStateOf(false) }
    LaunchedEffect(b.url) { if (bmp == null) { bmp = MdPics.load(b.url, tid); failed = bmp == null } }
    val m = bmp
    var full by remember(b.url) { mutableStateOf(false) }
    if (full && m != null) ZoomPicDialog({ full = false }, {
        FileCopyButton(m) { ctx ->
            withContext(Dispatchers.IO) {
                val out = java.io.ByteArrayOutputStream()
                check(m.asAndroidBitmap().compress(android.graphics.Bitmap.CompressFormat.PNG, 100, out))
                clipboardSnapshot(ctx, "image.png", out.toByteArray())
            }
        }
    }) { mod, close -> ZoomPic(m, b.alt, mod, close) }
    when {
        m != null -> androidx.compose.foundation.Image(m, b.alt, Modifier.widthIn(max = (m.width / 2).dp).heightIn(max = 360.dp).clip(RoundedCornerShape(8.dp)).border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(8.dp)).clickable { full = true }.testTag("md.image"), contentScale = ContentScale.Fit, alignment = Alignment.CenterStart)
        failed -> Text(streamed(b.alt.ifEmpty { b.url }), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp)
        else -> Box(Modifier.fillMaxWidth().height(96.dp).background(dcs.surfaceVariant))
    }
}

/** Debug check: the text as a message, or arriving 7 characters every 60 ms. */
@Composable
fun MdPreview(full: String, stream: Boolean) {
    // the check's picture stands in for any image address (the app only allows plain http to the hub)
    remember { java.io.File("/data/local/tmp/pic.png").takeIf { it.exists() }?.readBytes()?.let { b -> BitmapFactory.decodeByteArray(b, 0, b.size)?.asImageBitmap()?.let { bm -> Regex("\\]\\(([^)]+)\\)").findAll(full).forEach { m -> MdPics.cache.put(m.groupValues[1], bm) } } }; 0 }
    var n by remember { mutableStateOf(if (stream) 0 else full.length) }
    LaunchedEffect(Unit) { while (n < full.length) { delay(60); n = (n + 7).coerceAtMost(full.length) } }
    Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).statusBarsPadding().verticalScroll(rememberScrollState()).padding(14.dp)) { MdText(full.take(n)) }
}
