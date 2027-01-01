package dev.backplane.mobile

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.TextButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.focus.focusRequester
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import kotlinx.coroutines.launch
import org.json.JSONObject

// The data/1 additions on the phone: thread and project actions, search, the model picker, mention popup, bots and rooms (see native/host/src/data/ext.rs).

/** A flat list of actions in a dialog (the desktop's row menu): one tap each, on a rounded card. */
@Composable
fun ActionSheet(title: String, actions: List<Pair<String, () -> Unit>>, close: () -> Unit) {
    ActionSheet(title, actions, { it.first }, { Tr.t(it.first) }, close) { it.second() }
}

/** Keep the hub's label for tags and use the caller's display text once, including literal destination names. */
@Composable
internal fun <T> ActionSheet(title: String, items: List<T>, labelOf: (T) -> String, display: (T) -> String = labelOf, close: () -> Unit, pick: (T) -> Unit) {
    Dialog(onDismissRequest = close) {
        Column(Modifier.fillMaxWidth().clip(dShapeDialog).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeDialog).verticalScroll(rememberScrollState()).testTag("sheet")) {
            DText(title.ifEmpty { Msg.thread_new }, dcs.onSurfaceVariant, 13, Modifier.padding(12.dp), lines = 4)
            DLine()
            items.forEach { item ->
                val label = labelOf(item)
                Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable { close(); pick(item) }.padding(horizontal = 14.dp, vertical = 12.dp).testTag("sheet.$label"), contentAlignment = Alignment.CenterStart) {
                    Text(streamed(display(item)), color = if (label.startsWith("Delete") || label.startsWith("Remove")) dcs.error else dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp)
                }
                DLine()
            }
        }
    }
}

@Composable
fun TextPrompt(title: String, initial: String, ok: String, close: () -> Unit, done: (String) -> Unit) {
    var t by remember { mutableStateOf(initial) }
    Dialog(onDismissRequest = close) {
        Column(Modifier.fillMaxWidth().clip(dShapeDialog).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeDialog).padding(12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            DText(title, dcs.onSurfaceVariant, 13, lines = 2)
            DField(t, { t = it }, "", Modifier.testTag("prompt.field"))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) { DBtn(ok, true, t.isNotBlank(), Modifier.testTag("prompt.ok")) { close(); done(t.trim()) }; DBtn(Msg.common_cancel, false, onClick = close) }
        }
    }
}

/** The actions of a thread, as the desktop's header and row menu offer them. */
fun threadActions(t: DThread, rename: () -> Unit, confirmDelete: () -> Unit, search: (() -> Unit)? = null, buy: Pair<String, () -> Unit>? = null, fork: (() -> Unit)? = null, back: (() -> Unit)? = null): List<Pair<String, () -> Unit>> = buildList {
    buy?.let { add(it) } // Buy it heads the thread's tools, as on the desktop
    search?.let { add((if (DataClient.has("find")) Msg.android_find_inthread else Msg.android_search_inthread) to it) }
    add((if (t.pinned) "Unpin" else "Pin") to { DataClient.threadAct(t.id, if (t.pinned) "unpin" else "pin"); Unit })
    add((if (t.settled) "Unsettle" else "Settle") to { DataClient.threadAct(t.id, if (t.settled) "unsettle" else "settle"); Unit })
    // no Archive: it is Settle (the hub reads an archive as a settle)
    if (t.parent.isNotEmpty()) add("Move to top level" to { DataClient.threadAct(t.id, "detach"); Unit })
    // Fork thread, as the desktop's thread tools: a new thread that starts from this one's conversation (feature `fork`)
    fork?.takeIf { DataClient.has("fork") }?.let { add(Msg.tools_forkthread to it) }
    // a fork: its work goes back to the thread it forked from (with that thread's next message), and that thread opens, as on the desktop
    back?.takeIf { t.forkOf.isNotEmpty() }?.let { add(Msg.gpui_e_tools_back to it) }
    add("Rename" to rename)
    add("Delete…" to confirmDelete)
}

/** Extra inspect sheets shown at the top of a thread's action menu, matching iOS. */
fun threadInspectActions(
    onUsage: (() -> Unit)? = null,
    hasThreadContext: Boolean = false,
    onContext: () -> Unit = {},
): List<Pair<String, () -> Unit>> = buildList {
    onUsage?.let { add(Msg.gpui_usage_sheet_title to it) }
    if (hasThreadContext) add("Context & Prompt" to onContext)
}

@Composable
fun ThreadMenus(t: DThread, shown: Boolean, close: () -> Unit, deleted: () -> Unit = {}, search: (() -> Unit)? = null, buy: Pair<String, () -> Unit>? = null, opened: ((String) -> Unit)? = null, onUsage: (() -> Unit)? = null) {
    var renaming by remember(t.id) { mutableStateOf(false) }
    var deleting by remember(t.id) { mutableStateOf(false) }
    var contextOpen by remember(t.id) { mutableStateOf(false) }
    val inspectActions = threadInspectActions(
        onUsage = onUsage,
        hasThreadContext = DataClient.has("threadContext"),
        onContext = { contextOpen = true },
    )
    if (shown) ActionSheet(t.title, inspectActions + threadActions(t, { renaming = true }, { deleting = true }, search, buy, opened?.let { o -> { DataClient.forkThread(t.id, o); Unit } },
        opened?.let { o -> { DataClient.backToOriginal(t.id) { o(t.forkOf) }; Unit } }), close)
    if (contextOpen) ThreadContextSheet(t.id) { contextOpen = false }
    if (renaming) TextPrompt(Msg.android_thread_rename, t.title, Msg.menu_rename, { renaming = false }) { DataClient.threadAct(t.id, "rename", it) }
    if (deleting) ActionSheet(Msg.android_thread_delete_ask(t.title) + if (DataClient.deleteClosesTerms()) " " + Msg.thread_delete_terms else "", listOf("Delete thread" to { DataClient.threadAct(t.id, "delete"); deleted() }, "Keep it" to {}), { deleting = false })
}

/** A project's icon as the hub names it (present/badge.rs ICONS, the desktop's icons.json), as a Material glyph; any other name is the folder, so a mark is never blank. */
fun badgeGlyph(name: String): androidx.compose.ui.graphics.vector.ImageVector = BADGE_GLYPHS[name] ?: androidx.compose.material.icons.Icons.Default.Folder
val BADGE_GLYPHS: Map<String, androidx.compose.ui.graphics.vector.ImageVector> = androidx.compose.material.icons.Icons.Default.let { i -> mapOf(
    "folder" to i.Folder, "circuit-board" to i.DeveloperBoard, "cpu" to i.Memory, "zap" to i.Bolt, "radio" to i.SettingsInputAntenna, "box" to i.Inventory2,
    "layers" to i.Layers, "code" to i.Code, "terminal" to i.Terminal, "globe" to i.Public, "wrench" to i.Build, "flask-conical" to i.Science, "book" to i.Book,
    "star" to i.Star, "usb" to i.Usb, "plug" to i.Power, "presentation" to i.Slideshow, "gauge" to i.Speed, "file-text" to i.Description, "image" to i.Image) }

/** A project's badge: the hub's tints and icons (`badge.list`); a press is `project.act color|icon|pick`. */
@Composable
fun BadgeSheet(p: DProject, close: () -> Unit) {
    var list by remember { mutableStateOf<JSONObject?>(null) }
    var refused by remember(p.id) { mutableStateOf("") } // why the hub did not take the last press
    fun press(action: String, value: String = "") { refused = ""; DataClient.projectAct(p.id, action, value = value) { refused = it } }
    LaunchedEffect(p.id) { list = runCatching { DataClient.badgeList() }.getOrNull() }
    Dialog(onDismissRequest = close) {
        Column(Modifier.fillMaxWidth().clip(dShapeDialog).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeDialog).padding(12.dp).testTag("badge.sheet"), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            DMono(p.title, dcs.onSurfaceVariant, 11)
            if (refused.isNotEmpty()) DText(Tr.t(refused), dcs.error, 13, Modifier.testTag("badge.refused"))
            val l = list
            if (l == null) DMono(Msg.viewer_loading, dcs.onSurfaceVariant, 11)
            else {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val cs = l.optJSONArray("colors"); (0 until (cs?.length() ?: 0)).map { cs!!.getJSONObject(it).let { c -> c.optString("name") to c.optString("css") } }.forEach { (name, css) ->
                        val on = css.equals(p.css, ignoreCase = true)
                        Box(Modifier.size(24.dp).background(runCatching { Color(android.graphics.Color.parseColor(css)) }.getOrDefault(dcs.onSurfaceVariant))
                            .border(BorderStroke(if (on) 2.dp else 0.dp, dcs.onSurface)).clickable { press("color", name) }.testTag("badge.color.$name"))
                    }
                }
                val ia = l.optJSONArray("icons"); val icons = (0 until (ia?.length() ?: 0)).map { ia!!.optString(it) }
                icons.chunked(3).forEach { row ->
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        row.forEach { n -> Row(Modifier.weight(1f).clickable { press("icon", n) }.padding(vertical = 4.dp).testTag("badge.icon.$n"), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                            Icon(badgeGlyph(n), null, tint = if (n == p.icon) dcs.onSurface else dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp))
                            DMono((if (n == p.icon) "● " else "") + n, dcs.onSurface, 12) } }
                    }
                }
            }
            // Pick again: the hub's model chooses the icon anew (the person's choice is cleared)
            if (l != null) DBtn(Tr.t("Pick again"), false, modifier = Modifier.testTag("badge.again")) { press("pick") }
            DBtn(Msg.common_close, false, onClick = close)
        }
    }
}

@Composable
fun ProjectMenus(p: DProject, shown: Boolean, newSwarm: (DProject) -> Unit = {}, close: () -> Unit) {
    var renaming by remember(p.id) { mutableStateOf(false) }
    var removing by remember(p.id) { mutableStateOf(false) }
    var badge by remember(p.id) { mutableStateOf(false) }
    val terms = LocalTermsOpen.current
    if (shown) ActionSheet(p.title, listOfNotNull((Msg.android_swarm_new to { newSwarm(p) }).takeIf { Swarms.on() && p.mark == null }, ("Terminals" to { terms(p.id) }).takeIf { termsOn() }, "Rename" to { renaming = true }, "Badge…" to { badge = true }, "Remove project…" to { removing = true }), close)
    if (badge) BadgeSheet(p) { badge = false }
    if (renaming) TextPrompt(Msg.android_project_rename, p.title, Msg.menu_rename, { renaming = false }) { DataClient.projectAct(p.id, "rename", it) }
    if (removing) ActionSheet(Msg.android_project_remove_ask(p.title), listOf("Remove project" to { DataClient.projectAct(p.id, "remove") }, "Keep it" to {}), { removing = false })
}

/** Search over threads and projects (the hub's `search`), and under them what was said (its `messages`): a tap opens the thread at the message, marked. */
@Composable
fun SearchResults(q: String, open: (String) -> Unit) {
    var res by remember { mutableStateOf<DataClient.Found?>(null) }
    LaunchedEffect(q) { res = if (q.isBlank()) null else runCatching { DataClient.search(q) }.getOrNull() }
    val r = res
    if (r == null) { if (q.isNotBlank()) DText(Msg.android_searching, dcs.onSurfaceVariant, 14, Modifier.padding(12.dp)); return }
    if (r.threads.isEmpty() && r.projects.isEmpty() && r.messages.isEmpty()) { DText(Msg.android_search_none(q), dcs.onSurfaceVariant, 14, Modifier.padding(12.dp).testTag("search.none")); return }
    LazyColumn(Modifier.fillMaxSize().testTag("search.list")) {
        items(r.projects, key = { "sp:${it.id}" }) { p -> Column { DText(Msg.android_search_project(p.title), dcs.onSurface, 15, Modifier.fillMaxWidth().padding(12.dp), lines = 1); DLine() } }
        items(r.threads.filter { !it.history }, key = { "st:${it.id}" }) { t -> ThreadRowPublic(t) { open(t.id) } }
        // the old Scratch chats the search found, under their group's name (feature history)
        val old = r.threads.filter { it.history }
        if (old.isNotEmpty()) item("sh") { DMono(Msg.android_history_head, dfaint, 11, Modifier.fillMaxWidth().padding(start = 12.dp, top = 12.dp, bottom = 4.dp).testTag("search.history")) }
        items(old, key = { "sh:${it.id}" }) { t -> ThreadRowPublic(t) { open(t.id) } }
        if (r.messages.isNotEmpty()) item("sm") { DMono(Msg.android_search_messages, dfaint, 11, Modifier.fillMaxWidth().padding(start = 12.dp, top = 12.dp, bottom = 4.dp).testTag("search.messages")) }
        items(r.messages, key = { "sm:${it.thread}:${it.msg}" }) { m ->
            Column(Modifier.fillMaxWidth().clickable { DataClient.pendingMsg = m.msg; open(m.thread) }.padding(horizontal = 12.dp, vertical = 10.dp).testTag("search.msg")) {
                Text(streamed(marked(m.text, q, dcs.primary)), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, lineHeight = 19.sp, maxLines = 3, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                DMono(Tr.t(DataFind.who(m.role)) + " · " + m.title + (if (m.project.isNotEmpty()) " · " + m.project else "") + " · " + dAgo(m.at), dfaint, 11)
            }
            DLine()
        }
    }
}

/** A snippet with the words of `q` in bold (DataFind.marks). */
internal fun marked(text: String, q: String, c: Color) = androidx.compose.ui.text.buildAnnotatedString {
    append(text); DataFind.marks(text, q).forEach { addStyle(androidx.compose.ui.text.SpanStyle(fontWeight = androidx.compose.ui.text.font.FontWeight.Bold, color = c), it.first, it.last + 1) }
}

/** Localized, clean display label for an effort choice (uses `model.level.*` with fallback humanization for new harness levels). */
internal fun effortChoiceLabel(c: DChoice, hasExplicitAuto: Boolean): String {
    val raw = if (c.value.isEmpty()) (if (hasExplicitAuto) "default" else "auto") else c.value.lowercase()
    val translated = when (raw) {
        "default" -> Msg.model_level_default
        "auto" -> Msg.model_level_auto
        "off" -> Msg.model_level_off
        "none" -> Msg.model_level_none
        "minimal" -> Msg.model_level_minimal
        "low" -> Msg.model_level_low
        "medium" -> Msg.model_level_medium
        "high" -> Msg.model_level_high
        "xhigh" -> if (Tr.lang == "en") Msg.ios_effort_xhigh else Msg.model_level_xhigh
        "max" -> Msg.model_level_max
        "ultra" -> Msg.model_level_ultra
        "persistent" -> Msg.model_level_persistent
        else -> {
            val k = "model.level.$raw"
            if (Tr.has(k)) Tr.key(k) else c.label.ifEmpty { raw }.replace('_', ' ').replace('-', ' ')
        }
    }
    return translated.replaceFirstChar { if (it.isLowerCase()) it.titlecase() else it.toString() }
}

/** The picker the composer's chip opens: the hub's sections, the one in force marked. On a thread a press is the desktop's own request; before a thread exists it is
 *  remembered and sent with `thread.create`. It stays open, so a model and an effort are one visit. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PickerSheet(thread: String?, choice: DNewThreadChoice, choose: (DNewThreadChoice) -> Unit, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    var picker by remember { mutableStateOf<DPicker?>(null) }
    var err by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    suspend fun load(c: DNewThreadChoice) { try { picker = DataClient.picker(thread, c); err = "" } catch (e: Exception) { err = e.message ?: "" } }
    LaunchedEffect(Unit) { load(choice) }
    ModalBottomSheet(onDismissRequest = close, shape = dShapeSheet, containerColor = dcs.surfaceVariant, dragHandle = null, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
      // one height from the first frame: a sheet that opens empty and grows when the list arrives stays where it opened; short of the whole screen, it clears the status bar
      Column(Modifier.fillMaxWidth().fillMaxHeight(.85f)) {
        Row(Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            val activePv = picker?.sections?.firstOrNull { it.action == "provider" }?.choices?.firstOrNull { it.on }?.value
                ?: ProviderMarks.providerOfChip(picker?.chip ?: "")
            if (activePv.isNotEmpty()) { ProviderMark(activePv, 14.dp); Spacer(Modifier.width(6.dp)) }
            DMono(picker?.chip?.let(Tr::t) ?: " ", dcs.onSurface, 12, Modifier.weight(1f).testTag("picker.chip"))
            DText(Msg.android_done, dcs.primary, 14, Modifier.clip(dShape).clickable(onClick = close).padding(8.dp).testTag("picker.done"), bold = true, lines = 1)
        }
        DLine()
        if (picker?.sections?.any { it.action == "model" } == true) {
            DField(query, { query = it }, Msg.gpui_search_models, Modifier.padding(horizontal = 14.dp, vertical = 6.dp).testTag("picker.search"), single = true)
            DLine()
        }
        if (err.isNotEmpty()) Text(streamed(Tr.t(err)), Modifier.padding(horizontal = 14.dp, vertical = 8.dp).testTag("picker.error"), color = dcs.error, fontFamily = BpMono, fontSize = 12.sp)
        Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(bottom = 16.dp).testTag("models")) {
            fun press(s: DPickerSection, c: DChoice) {
                if (s.action == "provider") query = ""
                scope.launch {
                    if (thread != null) { try { DataClient.pick(thread, s.action, c.value); load(choice) } catch (e: Exception) { err = e.message ?: "" } }
                    else { val n = choice.set(s.action, c.value); choose(n); load(n) }
                }
            }
            val activeProvider = picker?.sections?.firstOrNull { it.action == "provider" }?.choices?.firstOrNull { it.on }?.value ?: ""
            picker?.sections?.forEach { s ->
                val visibleChoices = if (s.action == "model") ModelFilter.filterChoices(s.choices, query) else s.choices
                DMono(Tr.t(s.title).uppercase(), dfaint, 11, Modifier.padding(start = 14.dp, top = 14.dp, bottom = 4.dp))
                if (s.dial) SpeedDial(visibleChoices) { c -> press(s, c) }
                val hasExplicitAuto = s.action == "effort" && visibleChoices.any { it.value == "auto" }
                if (s.action == "model" && visibleChoices.isEmpty() && query.isNotBlank()) {
                    DMono(Msg.gpui_nothing_matches, dfaint, 12, Modifier.padding(horizontal = 14.dp, vertical = 8.dp))
                }
                visibleChoices.forEach { c ->
                    val displayLabel = if (s.action == "effort") effortChoiceLabel(c, hasExplicitAuto) else Tr.t(c.label)
                    // a model's star: the hub's own favorites, the ones the desktop shows and a hold on the composer's model lists
                    val pv = if (s.action == "model" && c.value.isNotEmpty()) activeProvider else ""
                    val starred = picker?.favorites?.takeIf { pv.isNotEmpty() }?.any { it.provider == pv && it.model == c.value }
                    Row(Modifier.fillMaxWidth().background(if (c.on) dcs.surfaceContainerHigh else Color.Transparent).clickable(enabled = c.ok) { press(s, c) }.heightIn(min = 44.dp).padding(horizontal = 14.dp, vertical = 6.dp).testTag("pick.${s.action}.${c.value}"), verticalAlignment = Alignment.CenterVertically) {
                        DMono(if (c.on) "✓" else "", dcs.primary, 13, Modifier.width(24.dp))
                        if (s.action == "provider") { ProviderMark(c.value, 16.dp); Spacer(Modifier.width(8.dp)) }
                        Column(Modifier.weight(1f)) {
                            Text(streamed(displayLabel), color = if (c.ok) dcs.onSurface else dfaint, fontFamily = BpMono, fontSize = 13.sp)
                            if (!c.ok && c.why.isNotEmpty()) DMono(Tr.t(c.why), dfaint, 11)
                            if (c.ok && c.note.isNotEmpty()) DMono(Tr.t(c.note), dfaint, 11)
                            if (c.cost.isNotEmpty()) DMono(Tr.t(c.cost), dfaint, 11)
                        }
                        if (starred != null) IconButton({ scope.launch { try { DataClient.star(pv, c.value, !starred); load(choice) } catch (e: Exception) { err = e.message ?: "" } } }, Modifier.size(44.dp).testTag("star.$pv/${c.value}")) {
                            Icon(if (starred) Icons.Default.Star else Icons.Default.StarBorder, if (starred) Msg.gpui_picker_favorite_remove else Msg.gpui_picker_favorite_add, tint = if (starred) dcs.primary else dfaint, modifier = Modifier.size(18.dp))
                        }
                    }
                }
            }
        }
      }
    }
}

/** The speed dial (issue #1166): a knob with one detent per speed the model takes, as the hub sends them (Normal first). A drag points it at the nearest detent,
 *  a tap goes to the next (back to Normal after the last), a mouse wheel or a keyboard's arrows step it (up and right faster), and TalkBack adjusts it.
 *  It always rests on a detent; nothing animates. */
@Composable
fun SpeedDial(choices: List<DChoice>, pick: (DChoice) -> Unit) {
    val n = choices.size
    val at = choices.indexOfFirst { it.on }.coerceAtLeast(0)
    val now by rememberUpdatedState(at)
    fun go(i: Int) { val j = i.coerceIn(0, n - 1); if (j != now) pick(choices[j]) }
    val accent = dcs.primary; val faint = dfaint
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        androidx.compose.foundation.Canvas(Modifier.size(64.dp).testTag("pick.speed.dial")
            .pointerInput(n) { detectTapGestures { pick(choices[(now + 1) % n]) } }
            .pointerInput(n) { detectDragGestures { ch, _ -> val c = size.width / 2f; val p = ch.position
                if (kotlin.math.hypot(p.x - c, p.y - c) > 6f) go(DialGeometry.nearest(n, DialGeometry.angle(c, c, p.x, p.y))) } }
            .pointerInput(n) { awaitPointerEventScope { while (true) { val e = awaitPointerEvent(); if (e.type == PointerEventType.Scroll) { val dy = e.changes.firstOrNull()?.scrollDelta?.y ?: 0f; if (dy != 0f) go(now + if (dy < 0) 1 else -1) } } } }
            .onKeyEvent { k -> if (k.type != KeyEventType.KeyDown) false else when (k.key) { Key.DirectionRight, Key.DirectionUp -> { go(now + 1); true }; Key.DirectionLeft, Key.DirectionDown -> { go(now - 1); true }; else -> false } }
            .focusable()
            .semantics { contentDescription = Tr.t("Speed"); stateDescription = Tr.t(choices.getOrNull(now)?.label ?: ""); progressBarRangeInfo = ProgressBarRangeInfo(now.toFloat(), 0f..(n - 1).toFloat(), (n - 2).coerceAtLeast(0))
                setProgress { v -> go(kotlin.math.round(v).toInt()); true } }
        ) {
            val c = Offset(size.width / 2, size.height / 2); val r = size.width / 2 - 5.dp.toPx()
            fun pt(deg: Double, rr: Float) = Offset(c.x + rr * kotlin.math.sin(Math.toRadians(deg)).toFloat(), c.y - rr * kotlin.math.cos(Math.toRadians(deg)).toFloat())
            drawCircle(faint, r, c, style = Stroke(1.5.dp.toPx()))
            DialGeometry.angles(n).forEachIndexed { i, a -> drawLine(if (i == at) accent else faint, pt(a, r + 1.dp.toPx()), pt(a, r + 5.dp.toPx()), 2.dp.toPx()) }
            val a = DialGeometry.angles(n).getOrNull(at) ?: 0.0
            drawLine(accent, pt(a, r * 0.2f), pt(a, r - 3.dp.toPx()), 3.dp.toPx(), cap = StrokeCap.Round)
        }
        Column(Modifier.padding(start = 14.dp)) {
            DMono(Tr.t(choices.getOrNull(at)?.label ?: ""), accent, 14, bold = true)
            choices.getOrNull(at)?.cost?.takeIf { it.isNotEmpty() }?.let { DMono(Tr.t(it), faint, 11) }
        }
    }
}

internal data class MentionToken(val sigil: Char, val query: String, val start: Int, val end: Int) {
    fun complete(draft: String, word: String): TextFieldValue {
        val suffix = draft.substring(end)
        val prefix = draft.take(start) + word
        val space = if (suffix.firstOrNull()?.isWhitespace() == true) "" else " "
        val next = prefix + space + suffix
        return TextFieldValue(next, TextRange(prefix.length + if (space.isNotEmpty() || suffix.startsWith(" ")) 1 else 0))
    }
}
internal fun mentionToken(field: TextFieldValue): MentionToken? {
    if (!field.selection.collapsed || field.composition != null) return null
    val text = field.text
    val caret = field.selection.end
    for (start in caret - 1 downTo 0) {
        val sigil = text[start]
        if (sigil.isWhitespace()) break
        if (sigil !in "@>%#&~$") continue
        if (start > 0 && !text[start - 1].isWhitespace() && text[start - 1] !in "([{\"'`,;") continue
        fun valid(c: Char) = c.isLetterOrDigit() || c in "_-" ||
            (sigil == '~' && c == '.') || (sigil == '&' && c in "/.:+[]") || (sigil == '$' && c == ':')
        val query = text.substring(start + 1, caret)
        if (query.length > 64 || !query.all(::valid)) return null
        var end = caret
        while (end < text.length && !text[end].isWhitespace() && text[end] !in ",;)]}\"'`") end++
        return MentionToken(sigil, query, start, end)
    }
    return null
}

@Composable
fun MentionPopup(field: TextFieldValue, thread: String, pick: (TextFieldValue) -> Unit) {
    if (!DataClient.has("mentions")) return
    val token = mentionToken(field) ?: return
    val draft = field.text
    val sigil = token.sigil.toString()
    val q = token.query
    if (sigil == "$" && !DataClient.has("skillrefs")) return
    var items by remember(thread, token.start, token.sigil) { mutableStateOf<List<DataClient.Mention>>(emptyList()) }
    val before = if (sigil == "%" || sigil == ">") draft.take(token.start) else ""
    LaunchedEffect(thread, token, before) { items = runCatching { DataClient.mentions(q, sigil, thread, before) }.getOrDefault(emptyList()) }
    if (items.isEmpty()) return
    Column(Modifier.fillMaxWidth().heightIn(max = 176.dp).clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).testTag("mentions").verticalScroll(rememberScrollState())) {
        items.forEach { it ->
            Row(Modifier.fillMaxWidth().clickable {
                // a picked word is a pill at once: the hub offered it, so it names something (a skill: one the agent has)
                val word = it.word.ifEmpty { it.sigil + (if (it.sigil in listOf("@", "#", "&")) it.label else it.id) }
                val next = token.complete(draft, word)
                DataClient.pillPicked(thread, it)
                pick(next)
            }.heightIn(min = 44.dp).padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                // a skill's row: its name whole, then as much of its description as fits
                if (it.sigil == "$") { DMono(it.label, dcs.onSurface, 12); Spacer(Modifier.width(10.dp)); DMono(it.detail, modifier = Modifier.weight(1f)) }
                else if (it.sigil == "~" && it.online != null) {
                    Column(Modifier.weight(1f)) {
                        DMono(it.word, dcs.onSurface, 12)
                        DMono(it.detail)
                    }
                    Spacer(Modifier.width(8.dp))
                    DMono(if (it.local) Msg.settings_threadenv_local else if (it.online) Msg.enterprise_remote_online else Msg.enterprise_remote_offline,
                        if (it.online) dok else dcs.onSurfaceVariant)
                }
                else { DMono(it.sigil + it.label, dcs.onSurface, 12, Modifier.weight(1f)); DMono(Tr.t(it.detail)) }
            }
        }
    }
}

/** A bot's or room's name row in the sidebar. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SidebarRow(sigil: String, name: String, detail: String, onLong: (() -> Unit)? = null, lead: (@Composable () -> Unit)? = null, onClick: () -> Unit) {
    // (a row with something more to offer, a bot's Delete bot, takes a long press, as a thread's row does)
    Column((if (onLong != null) Modifier.fillMaxWidth().combinedClickable(onClick = onClick, onLongClick = onLong) else Modifier.fillMaxWidth().clickable(onClick = onClick)).testTag("side.$sigil$name")) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            // a bot's cat (feature cats) in place of its sigil
            if (lead != null) lead() else DMono(sigil, dcs.primary, 13, bold = true); Spacer(Modifier.width(10.dp)); Text(streamed(name), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium); DMono(detail, dfaint)
        }
    }
}

@Composable
fun RoomScreen(room: DataClient.Room, back: () -> Unit) {
    // a room has a terminal of its own (`room:<id>`, in the home folder), for its Run in terminal too
    val ct = rememberChatTerm(RunInTerminal.roomKey(room.id))
    CompositionLocalProvider(LocalChatTerm provides ct) { RoomBody(room, back, ct) }
}

@Composable
@OptIn(ExperimentalFoundationApi::class)
private fun RoomBody(room: DataClient.Room, back: () -> Unit, chatTerm: ChatTerm?) {
    val scope = rememberCoroutineScope()
    var posts by remember(room.id) { mutableStateOf<List<DataClient.Post>>(emptyList()) }
    suspend fun load() { posts = runCatching { DataClient.roomPosts(room.id) }.getOrDefault(posts) }
    LaunchedEffect(room.id) { while (true) { load(); kotlinx.coroutines.delay(2500) } }
    // Delete post (feature `delete`): a long-press on the person's or a bot's post, asked first; the hub's `room.post.removed` reads the posts again
    LaunchedEffect(DataClient.roomPostsMoved) { if (DataClient.roomPostsMoved > 0) load() }
    var deleting by remember(room.id) { mutableStateOf<DataClient.Post?>(null) }
    deleting?.let { p -> AlertDialog(shape = dShapeDialog, onDismissRequest = { deleting = null }, title = { Text(Msg.room_post_delete_ask) }, text = { Text(Msg.thread_msg_delete_note, fontSize = 13.sp) },
        confirmButton = { TextButton({ deleting = null; scope.launch { DataClient.roomPostDelete(room.id, p.id); load() } }, Modifier.testTag("room.post.delete.yes")) { Text(Msg.common_delete, color = dcs.error) } },
        dismissButton = { TextButton({ deleting = null }) { Text(Msg.common_cancel) } }) }
    val canDel = DataClient.has("delete")
    Column(Modifier.fillMaxSize()) {
        DBar("#${room.name}", back) { ChatTermButton(chatTerm) }
        val list = chatList(room.id)
        LazyColumn(Modifier.weight(1f).fillMaxWidth().testTag("room.list"), state = list, contentPadding = PaddingValues(vertical = 8.dp)) {
            items(posts.size, key = { posts[it].id }) { i ->
                val p = posts[i]
                val press = if (canDel && MessageDelete.post(room.id, p.id, p.from)) Modifier.combinedClickable(onClick = {}, onLongClick = { deleting = p }) else Modifier
                if (SwarmUi.isRoomPostMine(p.from)) {
                    Column(Modifier.fillMaxWidth().padding(start = 32.dp, end = 12.dp, top = 6.dp, bottom = 6.dp).testTag("room.post.row"), horizontalAlignment = Alignment.End) {
                        Column(Modifier.clip(dShapeCard).then(press).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(horizontal = 10.dp, vertical = 8.dp)) {
                            if (p.text.isNotBlank()) MdText(p.text, links = p.links, images = p.images, copy = CopyLookup.of(p.copy, DataClient.has("copy")), allowRelativePaths = false, fillWidth = false)
                            p.images.forEach { PicByReply(p.id, it, 240) }
                        }
                        Row(Modifier.padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            if (p.text.isNotBlank()) CopyButton(p.text, word = true, tag = "room.post.copy", size = 12)
                            if (p.at > 0L) DMono(dAgo(swarmMs(p.at)), dfaint, 10)
                        }
                    }
                } else {
                    Column(Modifier.fillMaxWidth().then(press).padding(horizontal = 12.dp, vertical = 5.dp).testTag("room.post.row")) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            DMono(p.from, dcs.primary, 11, bold = true)
                            if (p.at > 0L) { Spacer(Modifier.weight(1f)); DMono(dAgo(swarmMs(p.at)), dfaint, 10) }
                        }
                        if (p.text.isNotBlank()) MdText(p.text, links = p.links, images = p.images, copy = CopyLookup.of(p.copy, DataClient.has("copy")), allowRelativePaths = false)
                        p.images.forEach { PicByReply(p.id, it, 240) }
                    }
                }
            }
        }
        ChatFooter(room.id, list, posts, "room") { it.id }
        DLine()
        RoomComposer(room.id, "room", Msg.android_room_post_to(room.name), { text, images -> DataClient.roomPost(room.id, text, images) }) { load() }
    }
}

/** The find bar over a thread (feature `find`): the words typed (2 or more letters, after a short pause) are the hub's `find`; it lands on the newest match, the arrows
 *  step older and newer through the hub's matches (DataFind.step) and `go` scrolls to each and marks it ("": none, the mark goes); X closes it and clears the mark. */
@Composable
fun FindBar(tid: String, close: () -> Unit, go: (String) -> Unit) {
    var q by remember(tid) { mutableStateOf("") }
    var res by remember(tid) { mutableStateOf<DataClient.FindRes?>(null) }
    var cur by remember(tid) { mutableStateOf(-1) }
    var err by remember(tid) { mutableStateOf("") }
    val focus = remember { androidx.compose.ui.focus.FocusRequester() }
    LaunchedEffect(q) {
        val w = q.trim(); if (w.length < 2) { if (res != null) go(""); res = null; cur = -1; return@LaunchedEffect }
        kotlinx.coroutines.delay(250)
        try {
            val r = DataClient.find(tid, w); val ms = r.matches.map { it.msg }
            val before = res?.takeIf { it.q == r.q }?.matches?.getOrNull(cur)?.msg
            res = r; err = ""; cur = DataFind.pick(ms, before); go(ms.getOrNull(cur) ?: "")
        } catch (e: Exception) { err = e.message ?: "" }
    }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    fun move(dir: Int) { val r = res ?: return; cur = DataFind.step(cur, r.matches.size, dir); r.matches.getOrNull(cur)?.msg?.let(go) }
    Column(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).testTag("find")) {
        Row(Modifier.fillMaxWidth().padding(start = 10.dp, end = 2.dp, top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) { DField(q, { q = it }, Msg.android_find_inthread, Modifier.focusRequester(focus).testTag("find.field")) }
            val r = res
            DMono(when { err.isNotEmpty() -> Msg.android_find_error; r == null -> ""; else -> DataFind.count(cur, r.matches.size, r.total, r.more, Msg.android_find_nomatch) { a, b -> Msg.android_find_count(a, b) } }, if (err.isNotEmpty()) dcs.error else dfaint, 11, Modifier.padding(horizontal = 8.dp).testTag("find.count"))
            val some = (r?.matches?.size ?: 0) > 0
            androidx.compose.material3.IconButton(onClick = { move(-1) }, enabled = some, modifier = Modifier.size(40.dp).testTag("find.prev")) { androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.Default.KeyboardArrowUp, Msg.android_find_prev, tint = if (some) dcs.onSurfaceVariant else dfaint) }
            androidx.compose.material3.IconButton(onClick = { move(1) }, enabled = some, modifier = Modifier.size(40.dp).testTag("find.next")) { androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.Default.KeyboardArrowDown, Msg.android_find_next, tint = if (some) dcs.onSurfaceVariant else dfaint) }
            androidx.compose.material3.IconButton(onClick = close, modifier = Modifier.size(40.dp).testTag("find.close")) { androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.Default.Close, Msg.common_close, tint = dcs.onSurfaceVariant) }
        }
        if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 11, Modifier.padding(start = 12.dp, bottom = 4.dp))
        DLine()
    }
}

/** "Search in thread" on a hub without `find`: what was said here with every word typed, newest first (the hub's `search` with `thread`); a tap goes to the message. The box
 *  takes the keyboard at once: the person asked to search. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FindInThread(tid: String, close: () -> Unit, go: (String) -> Unit) {
    var q by remember { mutableStateOf("") }
    var hits by remember { mutableStateOf<List<DataClient.Hit>?>(null) }
    var err by remember { mutableStateOf("") }
    LaunchedEffect(q) { if (q.isBlank()) { hits = null; return@LaunchedEffect }; kotlinx.coroutines.delay(250); try { hits = DataClient.searchIn(tid, q.trim()); err = "" } catch (e: Exception) { err = e.message ?: "" } }
    val focus = remember { androidx.compose.ui.focus.FocusRequester() }
    ModalBottomSheet(onDismissRequest = close, shape = dShapeSheet, containerColor = dcs.surfaceVariant, dragHandle = null, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(.85f).testTag("find")) {
            Row(Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                DMono(Msg.android_find_head, dcs.onSurfaceVariant, 11, Modifier.weight(1f))
                DText(Msg.android_done, dcs.primary, 14, Modifier.clip(dShape).clickable(onClick = close).padding(8.dp).testTag("find.done"), bold = true, lines = 1)
            }
            Box(Modifier.padding(horizontal = 12.dp)) { DField(q, { q = it }, Msg.android_find_hint, Modifier.focusRequester(focus).testTag("find.field")) }
            LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
            Spacer(Modifier.height(8.dp)); DLine()
            val h = hits
            when {
                err.isNotEmpty() -> DMono(Tr.t(err), dcs.error, 12, Modifier.padding(14.dp))
                h == null -> {}
                h.isEmpty() -> DText(Msg.android_find_none(q.trim()), dfaint, 14, Modifier.padding(14.dp).testTag("find.none"))
                else -> LazyColumn(Modifier.fillMaxWidth().weight(1f)) {
                    items(h, key = { it.msg + it.at }) { x ->
                        Column(Modifier.fillMaxWidth().clickable { close(); go(x.msg) }.padding(horizontal = 14.dp, vertical = 10.dp).testTag("find.hit")) {
                            DMono((if (x.role == "user") Msg.android_you else Msg.android_agent) + " · " + dAgo(x.at), dfaint, 11)
                            Text(streamed(x.text), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, maxLines = 3)
                        }
                        DLine()
                    }
                }
            }
        }
    }
}

/** What waits for the agent (the desktop's queue strip over the composer): each message's first line and the buttons the hub gives it (Steer sends it into the running turn now,
 *  Edit takes it back into the draft, Remove drops it). */
@Composable
fun QueueStrip(tid: String, rows: List<QRow>, recipient: String?) {
    val err = DataClient.queueError[tid] ?: ""
    Column(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp).testTag("thread.queue"), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        rows.forEach { r ->
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                if (r.delivery == null) {
                    DMono(Tr.t(r.tag).uppercase(), dfaint, 10)
                    Spacer(Modifier.width(8.dp))
                }
                DMono(r.shownText(), dcs.onSurface, 12, Modifier.weight(1f))
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End)) {
                r.buttons.filter { it.action != "q-up" }.forEach { b ->
                    // q-* the hub's queue, o-* its far outbox, u-* this phone's own outbox (Outbox.kt; never sent to the hub)
                    DMono(r.buttonLabel(b), if (b.action == "q-steer") dcs.primary else if (b.action.endsWith("-remove")) dcs.error else dcs.onSurfaceVariant, 12,
                        Modifier.clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).clickable { DataClient.queuePress(tid, b) }
                            .padding(horizontal = 10.dp, vertical = 5.dp).testTag("queue.${b.action}"), bold = b.action == "q-steer")
                }
            }
            r.delivery?.line(recipient)?.let { line ->
                Text(
                    streamed(line),
                    color = if (r.delivery.failed) dcs.error else dcs.onSurfaceVariant,
                    fontFamily = BpUi,
                    fontSize = 13.sp,
                    lineHeight = 18.sp,
                    modifier = Modifier.testTag("queue.delivery"),
                )
                r.delivery.extra().forEach { (_, label) -> DBtn(label, false, enabled = false) {} }
            }
        }
        if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 11)
    }
}

/** A hub-selected replacement, with UTF-16 offsets and the exact text to insert. */
internal data class CommandMenu(val start: Int, val end: Int, val hint: String, val error: String,
                                val mentions: Boolean, val items: List<Item>) {
    data class Item(val label: String, val desc: String, val insert: String)
    fun pick(text: String, index: Int): TextFieldValue? {
        val row = items.getOrNull(index) ?: return null
        if (start !in 0..text.length || end !in start..text.length) return null
        return TextFieldValue(text.replaceRange(start, end, row.insert), TextRange(start + row.insert.length))
    }
    companion object {
        suspend fun load(thread: String, field: TextFieldValue): CommandMenu {
            val r = DataClient.call("composer.complete", JSONObject().put("thread", thread)
                .put("text", field.text).put("caret", field.selection.end))
            return CommandMenu(r.getInt("start"), r.getInt("end"), r.optString("hint"),
                if (r.optBoolean("showError")) r.optString("error") else "", r.optBoolean("mentions"),
                r.getJSONArray("items").let { a -> List(a.length()) { a.getJSONObject(it) } }.map { Item(it.optString("label"), it.optString("desc"), it.getString("insert")) })
        }
    }
}

@Composable
internal fun CommandBar(menu: CommandMenu, selected: Int, pick: (Int) -> Unit) {
    if (menu.items.isNotEmpty()) {
        val scroll = rememberScrollState()
        val rowHeight = with(androidx.compose.ui.platform.LocalDensity.current) { 44.dp.roundToPx() }
        LaunchedEffect(selected) { scroll.scrollTo((selected - 3).coerceAtLeast(0) * rowHeight) }
        Column(Modifier.fillMaxWidth().heightIn(max = 176.dp).background(dcs.surfaceVariant)
            .testTag("command.menu").verticalScroll(scroll)) {
            menu.items.forEachIndexed { index, row ->
                Row(Modifier.fillMaxWidth().height(44.dp).clickable { pick(index) }.padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    DMono(row.label, if (index == selected) dcs.primary else dcs.onSurface, 12, Modifier.weight(1f), bold = index == selected)
                    DMono(row.desc, dfaint, 11, Modifier.weight(1f))
                }
            }
        }
    }
    if (menu.error.isNotEmpty()) DMono(menu.error, dcs.error, 12, Modifier.padding(horizontal = 12.dp))
    else if (menu.hint.isNotEmpty()) Row(Modifier.padding(horizontal = 12.dp)) {
        val split = menu.hint.indexOfAny(charArrayOf('>', ']')) + 1
        DMono(menu.hint.take(split), dcs.primary, 12, bold = true)
        DMono(menu.hint.drop(split), dfaint, 12)
    }
}
