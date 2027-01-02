package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

// A tap on a link in a message (docs/PHONE-DATA.md, "Links in messages"; the iOS app's DataLinks.swift is the same). Web addresses open in the browser, emails in Mail,
// phone numbers in the dialer. A backplane:// link or a path is asked of the hub (link.resolve), which says what it opens: a thread (also one on a linked machine), a
// project, a room, a file at a line, or a short note why not. DataRoot follows `DataClient.linkTarget`.
/** `swarm`: a room link to a swarm (the hub's `link.resolve` says so): its board opens, not a room's page. */
data class LinkTarget(val kind: Kind, val id: String, val path: String = "", val line: Int = 0, val n: Long = System.nanoTime(), val swarm: Boolean = false) {
    enum class Kind { THREAD, PROJECT, ROOM, FILE, SETTINGS }
}

private val reLineAnchorSuffix = Regex("#L\\d+(?:-L?\\d+)?$")
private val reColonLineSuffix = Regex("(?::\\d+){1,2}$")

internal fun lineAnchorOf(text: String): String {
    reLineAnchorSuffix.find(text)?.value?.let { return it }
    val noFrag = text.substringBefore('#')
    return reColonLineSuffix.find(noFrag)?.value ?: ""
}

/** What to ask the hub for a tapped link: a backplane:// address (this build's own scheme counts as it), or the path a bppath: link carries. */
private fun linkText(url: String): String? {
    pathOf(url)?.let { return it }
    if (url.startsWith("backplane://")) return url
    if (url.startsWith(BuildConfig.URL_SCHEME + "://")) return "backplane" + url.removePrefix(BuildConfig.URL_SCHEME)
    return null
}

// A tap can wait for hello or an RPC across a hub switch. Never resolve it on the new hub.
internal class LinkOrigin(private val hub: String) {
    fun accepts(current: String) = hub == current
}

fun DataClient.openLink(url: String, thread: String, project: String = "", basePath: String = "") {
    val text = linkText(url) ?: return
    val tappedPath = pathOf(url)
    if (tappedPath != null) {
        val c = MdLinks.ctx
        FileFetch.shareRoute(tappedPath)?.let { route ->
            if (c != null) { Downloads.share(c, route); return }
        }
    }
    val listed = tappedPath?.let { FileFetch.find(it, entries[thread].orEmpty().flatMap { e -> e.files }) }
    if (has("fileLinks") && listed != null && listed.open != "view") {
        MdLinks.ctx?.let { c -> Downloads.file(c, listed, thread); return }
    }
    val origin = LinkOrigin(usingKey)
    scope.launch {
        // a link tapped before the hub has said hello (a cached list, just launched) waits a moment for it: only the hub knows what `desktop~t9` is
        for (i in 0 until 50) {
            if (!origin.accepts(usingKey)) return@launch
            if (conn == DataClient.Conn.ONLINE && has("links")) break
            delay(100)
        }
        if (!origin.accepts(usingKey)) return@launch
        // a hub that does not know link.resolve: a thread link as before, the rest says so
        if (!has("links")) {
            val id = if (text.startsWith("backplane://thread/")) text.removePrefix("backplane://thread/").substringBefore('#').substringBefore('/') else ""
            val page = if (text.startsWith("backplane://settings/")) text.removePrefix("backplane://settings/").substringBefore('#').substringBefore('?').trimEnd('/') else null
            if (id.isNotEmpty()) linkTarget = LinkTarget(LinkTarget.Kind.THREAD, id)
            else if (page != null) linkTarget = LinkTarget(LinkTarget.Kind.SETTINGS, page)
            else say(Msg.android_link_old)
            return@launch
        }
        try {
            val targetUrl = if (listed != null && listed.absPath.isNotEmpty()) {
                val anchor = lineAnchorOf(text)
                if (anchor.isNotEmpty() && lineAnchorOf(listed.absPath).isEmpty()) listed.absPath + anchor else listed.absPath
            } else {
                text
            }
            val q = JSONObject().put("url", targetUrl).put("thread", thread)
            val resolvedProj = listed?.project?.ifEmpty { project } ?: project
            if (resolvedProj.isNotEmpty()) q.put("project", resolvedProj)
            if (basePath.isNotEmpty()) q.put("basePath", basePath)
            val r = call("link.resolve", q)
            if (!origin.accepts(usingKey)) return@launch
            linkTarget = when (r.optString("kind")) {
                "thread" -> LinkTarget(LinkTarget.Kind.THREAD, r.optString("thread"))
                "project" -> LinkTarget(LinkTarget.Kind.PROJECT, r.optString("project"))
                "room" -> LinkTarget(LinkTarget.Kind.ROOM, r.optString("room"), swarm = r.optBoolean("swarm"))
                "file" -> LinkTarget(LinkTarget.Kind.FILE, r.optString("thread"), r.optString("path"), r.optInt("line"))
                "download" -> { MdLinks.ctx?.let { c -> Downloads.file(c, DFileLink(r.optString("path"), r.optString("name"), r.optLong("size", -1L), "download", r.optString("project")), thread) }; null }
                "share" -> {
                    val shareRoute = FileFetch.shareRoute(r.optString("route"))
                    val c = MdLinks.ctx
                    if (shareRoute != null && c != null) Downloads.share(c, shareRoute)
                    else say(Tr.t(r.optString("note").ifEmpty { "That link does not open here." }))
                    null
                }
                "settings" -> LinkTarget(LinkTarget.Kind.SETTINGS, r.optString("page"))
                else -> {
                    // a file the reply lists that no viewer here opens is downloaded instead
                    val f = listed
                    val c = MdLinks.ctx
                    if (f != null && c != null) Downloads.file(c, f, thread) else say(Tr.t(r.optString("note").ifEmpty { "That link does not open here." })); null
                }
            }
        } catch (e: Exception) { if (origin.accepts(usingKey)) say(if (conn == DataClient.Conn.ONLINE) (e.message ?: Msg.android_link_failed) else Msg.android_link_offline) }
    }
}

/** A short note over the screen, gone by itself. */
fun DataClient.say(note: String) {
    linkNote = note
    scope.launch { delay(3500); if (linkNote == note) linkNote = "" }
}

/** The note a link that opens nothing leaves. */
@Composable
fun BoxScope.LinkNote() {
    val n = DataClient.linkNote
    if (n.isNotEmpty()) Text(streamed(Tr.t(n)), Modifier.align(Alignment.BottomCenter).padding(bottom = 70.dp, start = 16.dp, end = 16.dp).background(dcs.surfaceContainerHigh, dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(horizontal = 12.dp, vertical = 9.dp).testTag("link.note"),
        color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp)
}

/** Plain text with its links tappable (a user's message, a room post, a note): not Markdown, so `*` and `_` stay as typed. Selectable. */
/** `refs`: the message's reference words as the hub resolved them (data/1 `refs`): each is drawn as a pill in the word's place (SkillPillViews.kt). */
@Composable
fun LinkText(text: String, thread: String, modifier: Modifier = Modifier, color: Color = dcs.onSurface, size: Int = 13, lineHeight: Int = 0, mono: Boolean = true, refs: List<DPillRef> = emptyList(), links: List<DNamedLink> = emptyList()) {
    val ctx = LocalContext.current
    SideEffect { MdLinks.ctx = ctx.applicationContext; if (thread.isNotEmpty()) MdLinks.thread = thread }
    val link = dcs.primary
    val named = remember(text, links) { nameText(text, links, refWords) }
    val pills = rememberMessagePills(named.text, refs)
    val styled = remember(named, thread, link, pills) {
        buildAnnotatedString {
            namedRuns(named).forEach { (t, u) ->
                // (a pill's word is the pill's: what looks like a path inside it is no link)
                if (u == null || pills?.covers(length, length + t.length) == true) append(t)
                else withLink(LinkAnnotation.Clickable(u, TextLinkStyles(if (refKind(u).isNotEmpty()) SpanStyle(color = link, background = link.copy(alpha = .14f)) else SpanStyle(color = link, textDecoration = TextDecoration.Underline))) { MdLinks.open(u, thread) }) { append(t) }
            }
            pills?.style(this)
        }
    }
    val height = if (lineHeight > 0) lineHeight.sp else androidx.compose.ui.unit.TextUnit.Unspecified; val face = if (mono) BpMono else BpUi
    if (pills == null) SelectionContainer { Text(streamed(styled), modifier, color = color, fontSize = size.sp, lineHeight = height, fontFamily = face) }
    else Box(modifier) {
        SelectionContainer { Text(streamed(styled), pills.modifier, color = color, fontSize = size.sp, lineHeight = height, fontFamily = face, onTextLayout = { pills.layout = it }) }
        MessagePillPopup(pills, thread)
    }
}
