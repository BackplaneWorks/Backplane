package dev.backplane.mobile

import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextIndent
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

// The Diff page as the hub lays it out (feature codereview; `viewer.review`, ReviewModel): one column or two, hunks and picked lines
// staged, unstaged and discarded (`viewer.hunk`), comments written on lines and sent to the thread's agent one at a time or as a review
// (`review.code`). Every action is a request the hub decides; what is drawn where comes from ReviewModel (ReviewModelTest). The twins:
// web/src/viewers/diff-pane.ts, native/gpui/src/screens/diffview.rs.

private const val MODE_KEY = "bp.diff.mode"
private val CONTEXTS = listOf(3, 10, 25, 100000)

/** A Discard that waits for its Yes: the file, the hunk ("" the whole file), the picked lines, which of file, hunk or lines goes, its
 *  place as written (a hunk's header, `file:5-7`) and the button's words. */
private class DiscardAsk(val file: String, val hunk: String, val lines: List<Int>, val what: String, val kind: String, val yes: String)
/** One more thing the page's menu offers (the Diff tab's own: Commit & push, PR, Refresh). */
internal class DiffTool(val label: String, val tag: String, val enabled: Boolean, val run: () -> Unit)

/** A wrapped line's rest sits under the line's own indentation and a little more (ReviewModel.hang; the code's letters are 0.6 em wide). */
private fun hanging(text: String, max: Int) = TextStyle(textIndent = TextIndent(restLine = (ReviewModel.hang(text, max) * 0.6f).em))
/** The comment being written: a new one on a place, a reply to `reply`, or `edit` with its text. */
private class Writing(val file: String = "", val side: String = "", val l0: Int = 0, val l1: Int = 0, val place: String = "", val reply: String = "", val edit: String = "", val text: String = "")

/** The colours a line is drawn with: the row tints and the hub's word classes. */
private class Tones(val ok: Color, val bad: Color, val text: Color, val faint: Color, val line: Color, val pick: Color, val words: List<Color>)

@Composable
private fun tones(): Tones {
    val ok = dok; val bad = dcs.error; val text = dcs.onSurface; val faint = dfaint; val line = dcs.outlineVariant; val pick = dcs.primary.copy(alpha = .22f)
    // class & 7: plain, keyword, string, comment, number, type, function
    val words = listOf(text, dinput, dwarn, faint, dcs.tertiary, dcs.primary, dok)
    return remember(ok, bad, text, faint, line, pick, words) { Tones(ok, bad, text, faint, line, pick, words) }
}

/** A line's text in the hub's colours; a changed word (class & 8) on the stronger green or red of its row. */
private fun codeText(r: ReviewModel.Row, t: Tones): AnnotatedString = buildAnnotatedString {
    if (r.g.isEmpty()) { append(r.t.ifEmpty { " " }); return@buildAnnotatedString }
    val mark = when (r.k) { 1 -> t.ok.copy(alpha = .38f); 2 -> t.bad.copy(alpha = .38f); else -> Color.Unspecified }
    for (run in r.g) {
        val kind = run.cls and 7
        val changed = (run.cls and 8) != 0
        withStyle(SpanStyle(color = t.words.getOrElse(kind) { t.text }, background = if (changed) mark else Color.Unspecified, fontStyle = if (kind == 3) FontStyle.Italic else null)) { append(run.text) }
    }
    if (length == 0) append(" ")
}

/** The 3 dp green bar of a staged line, at the row's start. */
private fun Modifier.stagedBar(on: Boolean, c: Color): Modifier = if (!on) this else drawBehind { drawRect(c, size = Size(3.dp.toPx(), size.height)) }

private fun who(by: String): String = when (by) { "", "person", "you" -> Msg.secret_you; "agent" -> Msg.model_col_agent; else -> by }

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ReviewDiff(thread: DThread, tick: Int, tools: List<DiffTool>, onChanges: (Boolean) -> Unit, onGone: () -> Unit) {
    val ctx = LocalContext.current
    val prefs = remember { ctx.getSharedPreferences("data.ui", Context.MODE_PRIVATE) }
    val run = rememberCoroutineScope()
    var page by remember(thread.id) { mutableStateOf<ReviewModel.Page?>(null) }
    var scope by remember(thread.id) { mutableStateOf("thread") }
    var context by remember(thread.id) { mutableIntStateOf(3) }
    var modePref by remember { mutableStateOf(if (prefs.getString(MODE_KEY, "") == "split") "split" else "unified") }
    var loading by remember(thread.id) { mutableStateOf(true) }
    var busy by remember(thread.id) { mutableStateOf(false) }
    var said by remember(thread.id) { mutableStateOf("") }
    var saidBad by remember(thread.id) { mutableStateOf(false) }
    // Row indices belong to this rendering of the diff, including its context lines.
    var sel by remember(thread.id) { mutableStateOf<ReviewModel.Sel?>(null) }
    var writing by remember(thread.id) { mutableStateOf<Writing?>(null) }
    var asking by remember(thread.id) { mutableStateOf<DiscardAsk?>(null) }
    var shut by remember(thread.id) { mutableStateOf(emptySet<String>()) }       // files folded away
    var opened by remember(thread.id) { mutableStateOf(emptySet<String>()) }     // context stretches opened: "<file>:<from>"
    var shown by remember(thread.id) { mutableStateOf(emptySet<String>()) }      // resolved comments opened
    val gone by rememberUpdatedState(onGone); val changes by rememberUpdatedState(onChanges)

    fun tell(text: String, bad: Boolean = false) { said = text; saidBad = bad }
    fun showPage(next: ReviewModel.Page) {
        sel = sel?.takeIf { it.survives(page?.files.orEmpty(), next.files) }
        page = next
    }
    suspend fun again() { runCatching { DataClient.review(thread.id, scope, context) }.getOrNull()?.let(::showPage) }
    LaunchedEffect(thread.id, tick, scope, context) {
        loading = true
        try {
            val p = DataClient.review(thread.id, scope, context)
            if (p == null) { if (page == null) gone() }
            else { showPage(p); scope = p.scope; context = p.context }
        } catch (e: CancellationException) { throw e
        } catch (e: Exception) { if (page == null) gone() else tell(e.message ?: Msg.android_failed_generic, true) }
        loading = false
    }
    LaunchedEffect(page) { changes(page?.let { ReviewModel.hasChanges(it) } ?: false) }
    // a note leaves by itself (an error stays until the next one)
    LaunchedEffect(said, saidBad) { if (said.isNotEmpty() && !saidBad) { delay(6000); said = "" } }

    fun hunk(action: String, file: String, id: String, lines: List<Int> = emptyList()) {
        if (busy) return
        busy = true
        run.launch {
            try {
                val r = DataClient.hunk(thread.id, scope, context, action, file, id, lines)
                if (r.review != null) showPage(r.review) else again()
                sel = null; tell(r.text)
            } catch (e: CancellationException) { throw e
            } catch (e: Exception) { tell(e.message ?: Msg.android_failed_generic, true); again() }   // refused: the hub's reason, and the page as it is now
            finally { busy = false }
        }
    }
    fun code(op: String, done: String = "", after: () -> Unit = {}, extra: JSONObject.() -> Unit = {}) {
        if (busy) return
        busy = true
        run.launch {
            try {
                DataClient.reviewCode(thread.id, op, extra)
                after(); if (done.isNotEmpty()) tell(done)
                again()
            } catch (e: CancellationException) { throw e
            } catch (e: Exception) { tell(e.message ?: Msg.android_failed_generic, true) }
            finally { busy = false }
        }
    }
    fun submit(w: Writing, typed: String, send: Boolean) {
        val text = typed.trim(); if (text.isEmpty()) return
        val done = { if (writing === w) { writing = null; sel = null } }
        when {
            w.edit.isNotEmpty() -> code("edit", after = done) { put("id", w.edit); put("text", text) }
            w.reply.isNotEmpty() -> code("add", after = done) { put("parent", w.reply); put("text", text) }
            else -> code("add", if (send) Msg.gpui_c_dv_comment_sent else Msg.gpui_c_dv_comment_held, done) {
                put("file", w.file); put("side", w.side); put("l0", w.l0); put("l1", w.l1); put("text", text); put("scope", scope); put("context", context)
                if (send) put("send", true)
            }
        }
    }
    fun askDiscard(file: String, id: String, lines: List<Int>, what: String, kind: String) { asking = DiscardAsk(file, id, lines, what, kind, Tr.t(ReviewModel.actLabel("discard", kind))) }

    asking?.let { a ->
        AlertDialog(onDismissRequest = { asking = null }, shape = dShapeDialog,
            title = { Text(Msg.gpui_c_dv_discard_title, fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold) },
            text = { Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                // what goes: the file, then the hunk or the lines of it; and that it can be put back
                DMono(a.file, dcs.onSurface, 12, Modifier.testTag("diff.discard.file"), bold = true, lines = 4)
                DText(when (a.kind) { "file" -> Msg.android_diff_discard_what_file; "lines" -> Msg.android_diff_discard_what_lines; else -> Msg.android_diff_discard_what_hunk }, dcs.onSurface, 14, Modifier.testTag("diff.discard.kind"))
                if (a.what.isNotEmpty()) DMono(a.what, dcs.onSurfaceVariant, 12, Modifier.testTag("diff.discard.what"), lines = 4)
                DText(Msg.android_diff_discard_undo, dcs.onSurfaceVariant, 13, Modifier.padding(top = 4.dp).testTag("diff.discard.undo"))
            } },
            confirmButton = { DBtn(a.yes, false, modifier = Modifier.heightIn(min = 48.dp).testTag("diff.discard.confirm"), danger = true) { asking = null; hunk("discard", a.file, a.hunk, a.lines) } },
            dismissButton = { DBtn(Msg.common_cancel, false, modifier = Modifier.heightIn(min = 48.dp).testTag("diff.discard.cancel")) { asking = null } })
    }
    writing?.let { w -> WriteSheet(w, busy, { writing = null }) { text, send -> submit(w, text, send) } }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val width = maxWidth.value.toInt()
        val split = ReviewModel.effectiveMode(modePref, width) == "split"
        val narrow = ReviewModel.fellBack(modePref, width)
        val low = maxHeight < 420.dp   // a phone on its side: the bar is the list's first row, so the diff keeps the height
        val p = page
        // ---- what is shown, and how: one row. The scopes, Send review while comments wait, and a menu with the rest (one column or two,
        // the context, fold every file, and the tab's own Commit & push, PR and Refresh)
        val bar: @Composable () -> Unit = {
            Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant).height(48.dp).padding(start = 8.dp).testTag("diff.bar"), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                val scopes = p?.scopes?.takeIf { it.isNotEmpty() } ?: listOf(ReviewModel.Scope("thread", "Thread", null), ReviewModel.Scope("unstaged", "Unstaged", null), ReviewModel.Scope("staged", "Staged", null))
                Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()).testTag("diff.scopes")) {
                    scopes.forEachIndexed { i, s -> SegBtn(Tr.t(s.label) + (s.n?.takeIf { it > 0 }?.let { " $it" } ?: ""), s.id == scope, "diff.scope.${s.id}", i == 0, i == scopes.lastIndex) { if (s.id != scope) { scope = s.id; sel = null; opened = emptySet() } } }
                }
                if (p != null && p.held > 0) DBtn(Msg.gpui_c_dv_send_review + " · " + p.held, true, !busy, Modifier.heightIn(min = 36.dp).testTag("diff.send.review"), small = true) {
                    code("send", if (p.held == 1) Msg.gpui_c_dv_comment_sent else Msg.gpui_c_dv_review_sent)
                }
                Box {
                    var menu by remember { mutableStateOf(false) }
                    fun words(n: Int) = Msg.queue_context + " · " + if (n >= 100000) Msg.gpui_c_dv_whole else "$n"
                    fun mode(m: String) { modePref = m; prefs.edit().putString(MODE_KEY, m).apply() }
                    val more = Msg.common_more
                    Box(Modifier.size(48.dp).clip(dShape).clickable(role = Role.Button) { menu = true }.semantics { contentDescription = more }.testTag("diff.more"), contentAlignment = Alignment.Center) {
                        Icon(Icons.Filled.MoreVert, null, Modifier.size(20.dp), tint = dcs.onSurface)
                    }
                    DropdownMenu(menu, { menu = false }) {
                        @Composable fun pick(label: String, on: Boolean, tag: String, enabled: Boolean = true, press: () -> Unit) =
                            DropdownMenuItem(text = { DText(label, if (!enabled) dfaint else if (on) dcs.primary else dcs.onSurface, 14, bold = on, lines = 1) }, enabled = enabled, onClick = { menu = false; press() }, modifier = Modifier.semantics { selected = on }.testTag(tag))
                        Row(Modifier.testTag("diff.modes").padding(horizontal = 12.dp, vertical = 4.dp)) {
                            SegBtn(Msg.gpui_c_dv_unified, modePref != "split", "diff.mode.unified", true, false) { menu = false; mode("unified") }
                            SegBtn(Msg.gpui_split, modePref == "split", "diff.mode.split", false, true) { menu = false; mode("split") }
                        }
                        DLine()
                        CONTEXTS.forEach { n -> pick(words(n), n == context, "diff.context.$n") { if (n != context) { context = n; opened = emptySet() } } }
                        DLine()
                        if (p != null && p.files.size > 1) {
                            val all = p.files.all { it.name in shut }
                            pick(if (all) Msg.gpui_c_dv_expand else Msg.gpui_c_dv_collapse, false, "diff.fold.all") { shut = if (all) emptySet() else p.files.map { it.name }.toSet() }
                        }
                        tools.forEach { t -> pick(t.label, false, t.tag, t.enabled, t.run) }
                    }
                }
            }
            // two columns asked for on a screen too narrow for them: one column, and why, for as long as it is so
            if (narrow) DText(Msg.android_diff_narrow, dcs.onSurfaceVariant, 12, Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(start = 12.dp, end = 12.dp, bottom = 6.dp).testTag("diff.narrow"))
            DLine()
        }
        // the hub's line for the page: the list's first row
        val head: @Composable () -> Unit = { Column(Modifier.fillMaxWidth()) {
            if (low) bar()
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (loading || busy) CircularProgressIndicator(Modifier.size(12.dp).testTag("diff.busy"), strokeWidth = 1.5.dp)
                DMono(Tr.t(p?.summary.orEmpty()), dcs.onSurfaceVariant, 11, Modifier.weight(1f).testTag("diff.summary"), lines = 4)
            }
            DLine()
        } }
        Column(Modifier.fillMaxSize()) {
            if (!low) bar()
            // ---- what the last action answered, and the Discard that can be put back: they stay in sight
            if (said.isNotEmpty()) DMono(Tr.lines(said), if (saidBad) dcs.error else dcs.onSurface, 12, Modifier.fillMaxWidth().background(dcs.surfaceVariant).clickable { said = "" }.padding(horizontal = 12.dp, vertical = 6.dp).testTag("diff.said"), lines = 6)
            if (p != null && p.undo.isNotEmpty()) Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                DMono(Tr.t(p.undo), dcs.onSurfaceVariant, 11, Modifier.weight(1f).testTag("diff.undo.what"), lines = 2)
                DBtn(Msg.android_undo, false, !busy, Modifier.heightIn(min = 48.dp).testTag("diff.undo")) { hunk("undo", "", "") }
            }
            if (p == null) { head(); if (loading) CircularProgressIndicator(Modifier.padding(24.dp)); return@Column }

            // ---- the rows
            val rows = remember(p, split, shut, opened) { ReviewModel.layout(p, split, shut, opened) }
            val byId = remember(p) { p.comments.associateBy { it.id } }
            val density = LocalDensity.current
            // gutter digits per file: 4, more when a file's numbers are longer
            val gutters = remember(p, density) { p.files.map { f -> with(density) { (maxOf(4, f.lines.maxOfOrNull { maxOf(it.o.length, it.n.length) } ?: 0) * 6 + 4).sp.toDp() } } }
            val t = tones()
            fun tap(f: ReviewModel.File, ri: Int) { if (p.scope == scope && p.context == context) sel = ReviewModel.pick(sel, f.name, ri) }
            fun act(c: ReviewModel.Comment, what: String) {
                when (what) {
                    "show" -> shown = if (c.id in shown) shown - c.id else shown + c.id
                    "edit" -> writing = Writing(place = c.place, edit = c.id, text = c.text)
                    "reply" -> writing = Writing(place = c.place, reply = c.id)
                    "send" -> code("send", Msg.gpui_c_dv_comment_sent) { put("ids", JSONArray(listOf(c.id))) }
                    else -> code(what) { put("id", c.id) }   // resolve, reopen, drop
                }
            }
            LazyColumn(Modifier.weight(1f).fillMaxWidth().testTag("diff.list")) {
                item(key = "head", contentType = "head") { head() }
                items(rows.size, key = { rows[it].key }, contentType = { rows[it]::class }) { ix ->
                    when (val it = rows[ix]) {
                        is ReviewModel.Item.StrayHead -> DText(Msg.gpui_c_dv_stray, dcs.onSurfaceVariant, 12, Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).testTag("diff.stray"))
                        is ReviewModel.Item.Card -> byId[it.id]?.let { c -> CommentCard(c, it.outdated, c.id in shown, thread.id, busy) { what -> act(c, what) } }
                        is ReviewModel.Item.FileHead -> {
                            val f = p.files[it.fi]
                            FileHead(thread.id, f, it.fi, it.open, scope, p.comments.count { c -> c.file == f.name && c.state != "resolved" }, busy, { shut = if (it.open) shut + f.name else shut - f.name }) { a ->
                                if (a == "discard") askDiscard(f.name, "", emptyList(), "", "file") else hunk(a, f.name, "")
                            }
                        }
                        is ReviewModel.Item.Note -> DMono(when (it.what) { "binary" -> Msg.mobile_diff_binary; "renamed" -> Msg.mobile_diff_renamed; else -> Msg.android_diff_none }, dcs.onSurfaceVariant, 12, Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).testTag("diff.note.${it.fi}"))
                        is ReviewModel.Item.Hunk -> {
                            val f = p.files[it.fi]; val r = f.lines[it.ri]
                            HunkHead(r, it.fi, it.ri, scope, busy) { a -> if (a == "discard") askDiscard(f.name, r.h, emptyList(), r.t.trim(), "hunk") else hunk(a, f.name, r.h) }
                        }
                        is ReviewModel.Item.Line -> { val f = p.files[it.fi]; UnifiedRow(f.lines[it.ri], it.fi, it.ri, gutters[it.fi], sel?.has(f.name, it.ri) == true, t) { tap(f, it.ri) } }
                        is ReviewModel.Item.Two -> {
                            val f = p.files[it.fi]
                            Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min).testTag("diff.pair.${it.fi}.${maxOf(it.li, it.ri)}")) {
                                Half(f.lines.getOrNull(it.li), true, it.fi, it.li, gutters[it.fi], sel?.has(f.name, it.li) == true, t, Modifier.weight(1f).fillMaxHeight()) { tap(f, it.li) }
                                Box(Modifier.width(1.dp).fillMaxHeight().background(t.line))
                                Half(f.lines.getOrNull(it.ri), false, it.fi, it.ri, gutters[it.fi], sel?.has(f.name, it.ri) == true, t, Modifier.weight(1f).fillMaxHeight()) { tap(f, it.ri) }
                            }
                        }
                        is ReviewModel.Item.Folded -> {
                            val f = p.files[it.fi]
                            Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).background(dcs.surfaceVariant.copy(alpha = .5f)).clickable(role = Role.Button) { opened = opened + "${f.name}:${it.from}" }.padding(horizontal = 12.dp).testTag("diff.fold.${it.fi}.${it.from}"), contentAlignment = Alignment.CenterStart) {
                                DMono("⋯ ${it.to - it.from + 1} " + Msg.gpui_c_dv_unchanged, dcs.primary, 12)
                            }
                        }
                        is ReviewModel.Item.More -> DMono(Msg.viewer_diff_files_more(it.n), dcs.onSurfaceVariant, 12, Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).testTag("diff.more"), lines = 2)
                    }
                }
                if (p.files.isNotEmpty()) item(key = "hint", contentType = "hint") { DText(Msg.gpui_c_dv_hint_pick, dfaint, 12, Modifier.fillMaxWidth().padding(12.dp).testTag("diff.hint")) }
            }

            // ---- the picked lines: what may be done with them
            val s = sel?.takeIf { p.scope == scope && p.context == context }; val f = s?.let { x -> p.files.firstOrNull { it.name == x.file } }
            if (s != null && f != null) {
                val at = ReviewModel.commentAnchor(f.lines, s.a, s.b)
                val target = ReviewModel.lineTarget(f.lines, s.a, s.b)
                val place = at?.let { ReviewModel.place(f.name, it) }
                DLine()
                Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 8.dp, vertical = 6.dp).testTag("diff.selection"), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    DMono(place ?: Msg.gpui_c_dv_lines_picked, dcs.onSurface, 12, Modifier.padding(horizontal = 4.dp).testTag("diff.selection.place"), lines = 2)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        if (at != null && place != null) DBtn(Msg.native_review_comment, true, modifier = Modifier.heightIn(min = 48.dp).testTag("diff.selection.comment")) { writing = Writing(f.name, at.side, at.l0, at.l1, place) }
                        target?.acts?.forEach { a ->
                            DBtn(Tr.t(ReviewModel.actLabel(a, "lines")), false, !busy, Modifier.heightIn(min = 48.dp).testTag("diff.selection.$a"), danger = a == "discard") {
                                if (a == "discard") askDiscard(f.name, target.hunk, target.lines, place ?: Msg.gpui_c_dv_lines_picked, "lines") else hunk(a, f.name, target.hunk, target.lines)
                            }
                        }
                        DBtn(Msg.common_clear, false, modifier = Modifier.heightIn(min = 48.dp).testTag("diff.selection.clear")) { sel = null }
                    }
                }
            }
        }
    }
}

/** One of a row of choices that touch: lit when it is the one in use. Drawn small, as tall as a finger to the touch. */
@Composable
private fun SegBtn(label: String, on: Boolean, tag: String, first: Boolean, last: Boolean, press: () -> Unit) {
    val shape = RoundedCornerShape(topStart = if (first) 6.dp else 0.dp, bottomStart = if (first) 6.dp else 0.dp, topEnd = if (last) 6.dp else 0.dp, bottomEnd = if (last) 6.dp else 0.dp)
    Box(Modifier.clickable(role = Role.Tab, onClick = press).semantics { selected = on }.height(48.dp).testTag(tag), contentAlignment = Alignment.Center) {
        Box(Modifier.height(32.dp).clip(shape).background(if (on) dcs.primary else dcs.surfaceContainerHigh).border(BorderStroke(1.dp, if (on) dcs.primary else dcs.outlineVariant), shape).padding(horizontal = 10.dp), contentAlignment = Alignment.Center) {
            Text(label, color = if (on) dcs.onPrimary else dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
        }
    }
}

/** A small word in a frame: Staged, Pending, Outdated. */
@Composable
private fun Mark(word: String, c: Color, tag: String = "") {
    Text(word, Modifier.clip(dShape).background(c.copy(alpha = .14f)).border(BorderStroke(1.dp, c.copy(alpha = .5f)), dShape).padding(horizontal = 6.dp, vertical = 1.dp).let { if (tag.isEmpty()) it else it.testTag(tag) },
        color = c, fontFamily = BpMono, fontSize = 10.sp, maxLines = 1)
}
@Composable
private fun StagedMark(st: String, tag: String) {
    when (st) { "all" -> Mark(Msg.gpui_c_dv_staged, dok, tag); "some" -> Mark(Msg.gpui_c_dv_partly, dcs.primary, tag) }
}

/** A quiet button of words, as tall as a finger. */
@Composable
private fun Link(label: String, tag: String, enabled: Boolean = true, c: Color = dcs.primary, press: () -> Unit) {
    Box(Modifier.clip(dShape).clickable(enabled = enabled, role = Role.Button, onClick = press).heightIn(min = 48.dp).widthIn(min = 48.dp).padding(horizontal = 8.dp).testTag(tag), contentAlignment = Alignment.Center) {
        Text(label, color = if (enabled) c else dfaint, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
    }
}

/** A file's header: a tap folds it; its status letter, path, counts, how much is staged, its open comments, and what may be done to the whole file. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FileHead(tid: String, f: ReviewModel.File, i: Int, open: Boolean, scope: String, notes: Int, busy: Boolean, toggle: () -> Unit, act: (String) -> Unit) {
    val badge = ReviewModel.statusBadge(f.status)
    val tone = when (badge.tone) { "add" -> dok; "del" -> dcs.error; else -> dcs.primary }
    Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant)) {
        DLine()
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(onClick = toggle).padding(horizontal = 8.dp, vertical = 6.dp).testTag("diff.file.$i"), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (open) Icons.Filled.ExpandMore else Icons.Filled.ChevronRight, null, Modifier.size(16.dp), tint = dcs.onSurfaceVariant)
            Spacer(Modifier.width(6.dp))
            Text(badge.letter, color = tone, fontFamily = BpMono, fontSize = 12.sp, fontWeight = FontWeight.Bold)
            Spacer(Modifier.width(8.dp))
            // the folder dim, the file name bold, an old name after it; a long path wraps, nothing is cut
            val cut = f.name.lastIndexOf('/')
            Text(buildAnnotatedString {
                if (cut >= 0) withStyle(SpanStyle(color = dcs.onSurfaceVariant)) { append(f.name.substring(0, cut + 1)) }
                withStyle(SpanStyle(color = dcs.onSurface, fontWeight = FontWeight.Bold)) { append(f.name.substring(cut + 1)) }
                if (f.from.isNotEmpty()) withStyle(SpanStyle(color = dfaint)) { append(" ← "); append(f.from) }
            }, Modifier.weight(1f), fontFamily = BpMono, fontSize = 12.sp)
            Spacer(Modifier.width(8.dp))
            DMono("+${f.add}", dok, 11); Spacer(Modifier.width(6.dp)); DMono("−${f.del}", dcs.error, 11)
            // the file in the person's editor, at its first changed line (a deleted file has none to open)
            if (f.status != "deleted" && !f.binary) EditorMenu(tid, f.name, ReviewModel.firstChanged(f.lines), compact = true)
        }
        if (f.st == "all" || f.st == "some" || notes > 0 || f.acts.isNotEmpty()) FlowRow(Modifier.fillMaxWidth().padding(start = 30.dp, end = 8.dp, bottom = 4.dp), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (f.st == "all" || f.st == "some" || notes > 0) Row(Modifier.heightIn(min = if (f.acts.isEmpty()) 0.dp else 48.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                StagedMark(f.st, "diff.file.staged.$i")
                if (notes > 0) Mark(Msg.review_comments + " $notes", dcs.primary, "diff.file.comments.$i")
            }
            f.acts.forEach { a -> DBtn(Tr.t(ReviewModel.actLabel(a, "file")), false, !busy, Modifier.heightIn(min = 48.dp).testTag("diff.file.$a.$i"), danger = a == "discard") { act(a) } }
        }
        DLine()
    }
}

/** A hunk's header: its range, what follows it, how much is staged, and what may be done to it. */
@Composable
private fun HunkHead(r: ReviewModel.Row, fi: Int, ri: Int, scope: String, busy: Boolean, act: (String) -> Unit) {
    val parts = ReviewModel.headerParts(r.t)
    // the range and what follows it wrap in what the buttons leave; nothing is cut
    Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant.copy(alpha = .6f)).padding(horizontal = 8.dp, vertical = 4.dp).testTag("diff.hunk.$fi.$ri"), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(buildAnnotatedString {
            withStyle(SpanStyle(color = dcs.primary)) { append(parts.range) }
            if (parts.context.isNotEmpty()) withStyle(SpanStyle(color = dcs.onSurfaceVariant)) { append("  "); append(parts.context) }
        }, Modifier.weight(1f), fontFamily = BpMono, fontSize = 11.sp, lineHeight = 16.sp)
        StagedMark(r.st, "diff.hunk.staged.$fi.$ri")
        r.a.forEach { a -> DBtn(Tr.t(ReviewModel.actLabel(a)), false, !busy, Modifier.heightIn(min = 48.dp).testTag("diff.hunk.$a.$fi.$ri"), danger = a == "discard") { act(a) } }
    }
}

/** A line number of the gutter. */
@Composable
private fun Num(n: String, w: Dp, c: Color) {
    Text(n, Modifier.width(w).padding(top = 1.dp), color = c, fontFamily = BpMono, fontSize = 10.sp, lineHeight = 17.sp, maxLines = 1, softWrap = false, textAlign = TextAlign.End)
}

/** One row in one column: both line numbers (a tap picks the line), its sign, its text wrapped. A note row is dim and cannot be picked. */
@Composable
private fun UnifiedRow(r: ReviewModel.Row, fi: Int, ri: Int, gutter: Dp, picked: Boolean, t: Tones, tap: () -> Unit) {
    if (r.k == 3) {
        Text(r.t, Modifier.fillMaxWidth().padding(start = gutter * 2 + 26.dp, end = 8.dp, top = 1.dp, bottom = 1.dp).testTag("diff.row.$fi.$ri"), color = t.faint, fontFamily = BpMono, fontSize = 12.sp, fontStyle = FontStyle.Italic)
        return
    }
    val bg = when { picked -> t.pick; r.k == 1 -> t.ok.copy(alpha = .12f); r.k == 2 -> t.bad.copy(alpha = .12f); else -> Color.Transparent }
    val text = remember(r, t) { codeText(r, t) }
    Row(Modifier.fillMaxWidth().background(bg).stagedBar(r.s, t.ok).height(IntrinsicSize.Min).testTag("diff.row.$fi.$ri").semantics { selected = picked }) {
        Row(Modifier.fillMaxHeight().clickable(onClickLabel = Msg.gpui_c_dv_lines_picked, onClick = tap).padding(start = 3.dp).testTag("diff.no.$fi.$ri")) {
            Num(r.o, gutter, if (picked) dcs.primary else dfaint); Num(r.n, gutter, if (picked) dcs.primary else dfaint)
        }
        Text(when (r.k) { 1 -> "+"; 2 -> "−"; else -> "" }, Modifier.width(18.dp).padding(vertical = 1.dp), color = if (r.k == 1) t.ok else t.bad, fontFamily = BpMono, fontSize = 12.sp, lineHeight = 17.sp, textAlign = TextAlign.Center)
        Text(text, Modifier.weight(1f).padding(top = 1.dp, bottom = 1.dp, end = 8.dp), color = t.text, fontFamily = BpMono, fontSize = 12.sp, lineHeight = 17.sp, softWrap = true, style = remember(r.t) { hanging(r.t, 24) })
    }
}

/** One side of a row of two columns: the old line (removed: red) or the new one (added: green), its number and its text wrapped; empty when the other side has no partner. */
@Composable
private fun Half(r: ReviewModel.Row?, old: Boolean, fi: Int, ri: Int, gutter: Dp, picked: Boolean, t: Tones, modifier: Modifier, tap: () -> Unit) {
    if (r == null) { Box(modifier.background(dcs.surfaceVariant.copy(alpha = .35f))); return }
    val bg = when { picked -> t.pick; r.k == 0 -> Color.Transparent; old -> t.bad.copy(alpha = .12f); else -> t.ok.copy(alpha = .12f) }
    val text = remember(r, t) { codeText(r, t) }
    Row(modifier.background(bg).stagedBar(r.s, t.ok).semantics { selected = picked }) {
        Box(Modifier.fillMaxHeight().clickable(onClickLabel = Msg.gpui_c_dv_lines_picked, onClick = tap).padding(start = 3.dp).testTag("diff.no.${if (old) "old" else "new"}.$fi.$ri")) {
            Num(if (old) r.o else r.n, gutter, if (picked) dcs.primary else dfaint)
        }
        Spacer(Modifier.width(8.dp))
        Text(text, Modifier.weight(1f).padding(top = 1.dp, bottom = 1.dp, end = 6.dp), color = t.text, fontFamily = BpMono, fontSize = 12.sp, lineHeight = 17.sp, softWrap = true, style = remember(r.t) { hanging(r.t, 10) })
    }
}

/** A comment under its line (or outdated, with the lines it was written on): who, where, its state, the text, replies, and what may be
 *  done with it. A resolved one is one line until shown. `act`: show, send, edit, reply, resolve, reopen or drop. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CommentCard(c: ReviewModel.Comment, outdated: Boolean, open: Boolean, thread: String, busy: Boolean, act: (String) -> Unit) {
    val tone = when (c.state) { "held" -> dwarn; "open" -> dcs.primary; else -> dfaint }
    val word = when (c.state) { "held" -> Msg.gpui_c_dv_pending; "open" -> Msg.gpui_c_dv_sent; else -> Msg.native_review_resolved }
    Column(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp).clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, tone.copy(alpha = .6f)), dShapeCard).padding(horizontal = 10.dp, vertical = 6.dp).testTag("diff.comment.${c.id}")) {
        if (c.state == "resolved" && !open) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Mark(word, tone, "diff.comment.state.${c.id}")
                Text(c.place, Modifier.weight(1f), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Link(Msg.common_show, "diff.comment.show.${c.id}") { act("show") }
                Link(Msg.review_reopen, "diff.comment.reopen.${c.id}", !busy) { act("reopen") }
            }
            return@Column
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Mark(word, tone, "diff.comment.state.${c.id}")
            if (outdated) Mark(Msg.gpui_c_dv_outdated, dcs.error, "diff.comment.outdated.${c.id}")
            DMono(c.place, dcs.onSurface, 11, lines = 3)
            DMono(listOf(who(c.by), dAgo(c.at * 1000)).filter { it.isNotEmpty() }.joinToString(" · "), dfaint, 11)
        }
        if (outdated && c.snip.isNotEmpty()) Text(c.snip, Modifier.fillMaxWidth().padding(top = 6.dp).clip(dShape).background(dview).padding(6.dp).testTag("diff.comment.snip.${c.id}"), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp)
        MdText(c.text, Modifier.padding(top = 6.dp).testTag("diff.comment.text.${c.id}"), thread = thread)
        c.replies.forEach { r ->
            Column(Modifier.fillMaxWidth().padding(top = 8.dp, start = 10.dp).testTag("diff.comment.reply.${r.id}")) {
                DMono(listOf(who(r.by), dAgo(r.at * 1000)).filter { it.isNotEmpty() }.joinToString(" · "), dfaint, 11)
                MdText(r.text, Modifier.padding(top = 2.dp), thread = thread)
            }
        }
        FlowRow(Modifier.padding(top = 2.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            if (c.state == "resolved") {
                Link(Msg.common_hide, "diff.comment.show.${c.id}") { act("show") }
                Link(Msg.review_reopen, "diff.comment.reopen.${c.id}", !busy) { act("reopen") }
            } else {
                Link(Msg.review_reply, "diff.comment.reply.${c.id}") { act("reply") }
                if (c.state == "held") {
                    Link(Msg.queue_edit, "diff.comment.edit.${c.id}") { act("edit") }
                    Link(Msg.gpui_c_dv_send_now, "diff.comment.send.${c.id}", !busy) { act("send") }
                }
                Link(Msg.review_resolve, "diff.comment.resolve.${c.id}", !busy) { act("resolve") }
                Link(Msg.common_delete, "diff.comment.drop.${c.id}", !busy, dcs.error) { act("drop") }
            }
        }
    }
}

/** The sheet a comment is written in: its place, a Markdown field of several lines, and Add to review or Send now (a reply: Reply; an edit: Save). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WriteSheet(w: Writing, busy: Boolean, close: () -> Unit, submit: (String, Boolean) -> Unit) {
    var text by remember(w) { mutableStateOf(w.text) }
    val plain = w.reply.isEmpty() && w.edit.isEmpty()
    ModalBottomSheet(onDismissRequest = close, shape = dShapeSheet, containerColor = dcs.surfaceVariant, dragHandle = null, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp).testTag("diff.write"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            DMono((if (w.edit.isNotEmpty()) Msg.gpui_c_dv_edit_comment else if (w.reply.isNotEmpty()) Msg.review_reply else Msg.native_review_comment).uppercase(), dfaint, 11)
            if (w.place.isNotEmpty()) DMono(w.place, dcs.primary, 12, Modifier.testTag("diff.write.place"), lines = 3)
            OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth().heightIn(min = 120.dp).testTag("diff.write.text"), readOnly = busy, textStyle = TextStyle(color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp),
                placeholder = { Text(Msg.gpui_c_dv_placeholder, color = dfaint, fontFamily = BpUi, fontSize = 15.sp) }, minLines = 4, maxLines = 12, shape = dShape)
            if (plain) DText(Msg.gpui_c_dv_write_hint, dfaint, 12)
            Row(Modifier.fillMaxWidth().padding(bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                DBtn(Msg.common_cancel, false, modifier = Modifier.heightIn(min = 48.dp).testTag("diff.write.cancel"), onClick = close)
                val ready = text.isNotBlank() && !busy
                if (plain) DBtn(Msg.gpui_c_dv_send_now, false, ready, Modifier.heightIn(min = 48.dp).testTag("diff.write.send")) { submit(text, true) }
                DBtn(if (w.edit.isNotEmpty()) Msg.common_save else if (w.reply.isNotEmpty()) Msg.review_reply else Msg.gpui_c_dv_add, true, ready, Modifier.heightIn(min = 48.dp).testTag("diff.write.add"), busy = busy) { submit(text, false) }
            }
        }
    }
}
