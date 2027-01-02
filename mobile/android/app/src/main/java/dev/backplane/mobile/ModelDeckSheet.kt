package dev.backplane.mobile

import android.view.HapticFeedbackConstants
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PageSize
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Security
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.StarBorder
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.SheetValue
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.min
import kotlin.math.roundToInt

// The full model picker, for a thumb: a wheel of agents on top, each agent's models as tiles on its own page under it, and the dock, where effort is a ramp
// to slide along and the model in force stands beside the one that would take its place. Everything here is a draft until Set; putting the sheet away any
// other way changes nothing. A star is kept at once and never moves the draft or the thread. The rules are ModelDeck's; iOS has the same (ModelDeckSheet.swift).

internal const val DECK_STARS = "*"
internal const val DECK_MORE = "+"

/** [thread] null: a thread that does not exist yet; Set then fills [choice]. [start]: the page to open on, "" the agent in force. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun PickerSheet(thread: String?, choice: DNewThreadChoice, choose: (DNewThreadChoice) -> Unit, start: String = "", close: () -> Unit) {
    val scope = rememberCoroutineScope(); val view = LocalView.current
    var deck by remember { mutableStateOf<ModelDeck?>(null) }
    var draft by remember { mutableStateOf<DeckPick?>(null) }
    var err by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var searching by remember { mutableStateOf(false) }
    var query by remember { mutableStateOf("") }
    val row = thread?.let { id -> DataClient.threads.firstOrNull { it.id == id } }
    fun tick() { if (AppSettings.haptics) view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK) }
    suspend fun load() {
        try {
            var d = DataClient.modelDeck(thread, choice)
            // what an older hub listed for the other agents stays
            deck?.let { was -> was.agents.filter { it.listed && d.agent(it.id)?.listed == false }.forEach { d = d.adding(it.id, was) } }
            deck = d; err = ""
        } catch (e: Exception) { err = e.message ?: "" }
    }
    // (another client may move the thread while the sheet is open: what is "now" follows, the draft stays)
    LaunchedEffect(row?.provider, row?.chip) { load() }
    fun change(p: DeckPick) { err = ""; if (p != (draft ?: deck?.now)) tick(); draft = p }
    fun pick(m: DeckModel) { if (m.ok) change((draft ?: deck?.now ?: DeckPick()).copy(provider = m.provider, model = m.value)) }
    fun star(m: DeckModel) {
        val d = deck ?: return; val on = !d.starred(m); deck = d.starring(m, on); tick()
        scope.launch {
            try { DataClient.star(m.provider, m.value, on); err = "" } catch (e: Exception) { err = e.message ?: "" }
            runCatching { DataClient.modelDeck(thread, choice) }.onSuccess { now -> deck = deck?.copy(stars = now.stars) }
        }
    }
    fun set() {
        val d = deck ?: return; val p = draft ?: return
        if (busy || !d.changed(p)) return
        val to = d.settled(p)
        if (thread == null) { choose(d.choice(choice, to)); close(); return }
        busy = true; err = ""
        scope.launch {
            try { DataClient.setModel(thread, d, to); busy = false; close() } catch (e: Exception) { val said = e.message ?: ""; load(); err = said; busy = false }
        }
    }

    // Set is on its way: nothing closes the sheet, as a message written then could run before the approval level chosen with it
    val leave = { if (!busy) close() }; val stays = remember { { to: SheetValue -> to != SheetValue.Hidden || !busy } }
    ModalBottomSheet(onDismissRequest = leave, shape = dShapeSheet, containerColor = dcs.surfaceVariant, dragHandle = null, sheetMaxWidth = 860.dp,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = stays), properties = ModalBottomSheetProperties(shouldDismissOnBackPress = !busy)) {
        // one height from the first frame: a sheet that opens empty and grows when the list arrives stays where it opened; short of the whole screen, it clears the status bar
        Column(Modifier.fillMaxWidth().fillMaxHeight(.92f)) {
            DeckHead(searching, query, { query = it }, { searching = it; if (!it) query = "" }, held = busy, leave)
            val d = deck; val to = draft ?: d?.now ?: DeckPick()
            if (d == null) Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                if (err.isEmpty()) CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.dp) else DText(Tr.t(err), dcs.error, 14, Modifier.padding(24.dp).testTag("picker.error"))
            } else BoxWithConstraints(Modifier.fillMaxWidth().weight(1f)) {
                // lying on its side there is width to spare and no height: the dock stands beside the models
                val beside = maxWidth >= 560.dp && maxWidth > maxHeight; val dock = if (beside) min(300f, maxWidth.value * .4f).dp else 0.dp
                val models: @Composable (Modifier) -> Unit = { mod -> Box(mod) {
                    if (searching) DeckResults(d, to, query, { pick(it) }, { star(it) })
                    else DeckPages(d, to, start, { pick(it) }, { star(it) }, { change(it) }) { id ->
                        if (d.agent(id)?.listed == false) try { val o = DataClient.modelDeck(thread, choice.set("provider", id)); deck = deck?.adding(id, o) } catch (e: Exception) { err = e.message ?: "" }
                    }
                } }
                val docked: @Composable (Modifier) -> Unit = { mod -> DeckDock(d, to, row?.state == "working", busy, err, slim = !beside && searching && WindowInsets.isImeVisible, beside, low = this.maxHeight < 400.dp, mod, change = { change(it) }, set = { set() }) }
                if (beside) Row { models(Modifier.weight(1f).fillMaxHeight()); docked(Modifier.width(dock).fillMaxHeight()) }
                else Column { models(Modifier.fillMaxWidth().weight(1f)); docked(Modifier.fillMaxWidth()) }
            }
        }
    }
}

private object DeckWords {
    fun name(m: DeckModel) = if (m.value.isEmpty() || m.name.isEmpty()) Tr.t("Default") else m.name
    /** "High"; the words of `model.level.*`, a new level's own. */
    fun level(value: String, label: String = ""): String {
        val raw = value.ifEmpty { "auto" }.lowercase(); val k = "model.level.$raw"
        val w = if (raw == "xhigh" && Tr.lang == "en") Msg.ios_effort_xhigh else if (Tr.has(k)) Tr.key(k) else label.ifEmpty { raw }.replace('_', ' ').replace('-', ' ')
        return w.replaceFirstChar { if (it.isLowerCase()) it.titlecase() else it.toString() }
    }
    fun agent(id: String) = when (id) { "claude" -> "Claude"; "codex" -> "Codex"; "grok" -> "Grok"; "muse" -> "Muse"; "antigravity" -> "Antigravity"; "opencode" -> "OpenCode"; "pi" -> "Pi"; "omp" -> "Oh My Pi"; "deepseek" -> "DeepSeek"; else -> id }
    /** The hub's reason in the page's language, begun as a sentence. */
    fun sentence(why: String) = Tr.t(why).replaceFirstChar { if (it.isLowerCase()) it.titlecase() else it.toString() }
    /** What goes with a model: "High · Fast". */
    fun rest(d: ModelDeck, p: DeckPick): String {
        val m = d.model(p) ?: return ""
        return listOfNotNull(m.efforts.firstOrNull { it.value == p.effort }?.let { level(it.value, it.label) }, m.speeds.firstOrNull { p.speed.isNotEmpty() && it.value == p.speed }?.let { Tr.t(it.label) }).joinToString(" · ")
    }
    fun title(d: ModelDeck, p: DeckPick) = d.model(p)?.let { name(it) } ?: p.model.ifEmpty { Tr.t("Default") }
}
@Composable private fun tint(agent: String): Color = ProviderMarks.spec(agent)?.let { Color(0xFF000000L or it.color) } ?: dcs.primary

@Composable private fun DeckHead(searching: Boolean, query: String, type: (String) -> Unit, search: (Boolean) -> Unit, held: Boolean, close: () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 54.dp).padding(start = 14.dp, end = 4.dp, top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        if (searching) {
            DField(query, type, Msg.gpui_search_models, Modifier.weight(1f).testTag("picker.search"), single = true)
            IconButton({ search(false) }, Modifier.size(48.dp).testTag("picker.search.close")) { Icon(Icons.Default.Close, Msg.common_close, tint = dcs.onSurface) }
        } else {
            DText(Msg.common_cancel, if (held) dcs.primary.copy(alpha = .4f) else dcs.primary, 16, Modifier.clip(dShape).clickable(enabled = !held, role = Role.Button, onClick = close).padding(vertical = 12.dp, horizontal = 2.dp).testTag("picker.cancel"), lines = 1)
            DText(Msg.model_deck_title, dcs.onSurface, 16, Modifier.weight(1f).wrapContentWidth().semantics { heading() }.testTag("picker.chip"), bold = true, lines = 1)
            IconButton({ search(true) }, Modifier.size(48.dp).testTag("picker.find")) { Icon(Icons.Default.Search, Msg.gpui_search_models, tint = dcs.onSurface) }
        }
    }
}

/** The wheel and the pages under it: one turns the other. The one a finger moves leads; the other follows when it has come to rest. */
@Composable private fun DeckPages(d: ModelDeck, pick: DeckPick, start: String, choose: (DeckModel) -> Unit, star: (DeckModel) -> Unit, change: (DeckPick) -> Unit, more: suspend (String) -> Unit) {
    val ids = remember(d) { (if (d.stars == null) emptyList() else listOf(DECK_STARS)) + d.agents.map { it.id } + (if (d.approvals.isEmpty() && d.accounts.isEmpty()) emptyList() else listOf(DECK_MORE)) }
    val first = remember { ids.indexOf(start.ifEmpty { d.now.provider }).coerceAtLeast(0) }
    val pages = rememberPagerState(first) { ids.size }; val wheel = rememberPagerState(first) { ids.size }
    val scope = rememberCoroutineScope()
    LaunchedEffect(pages.settledPage) { if (wheel.currentPage != pages.settledPage && !wheel.isScrollInProgress) wheel.animateScrollToPage(pages.settledPage) }
    LaunchedEffect(wheel.settledPage) { if (pages.currentPage != wheel.settledPage && !pages.isScrollInProgress) pages.animateScrollToPage(wheel.settledPage) }
    LaunchedEffect(pages.currentPage, ids) { ids.getOrNull(pages.currentPage)?.let { more(it) } }
    Column {
        DeckWheel(d, ids, pick, wheel, pages.currentPage) { i -> scope.launch { wheel.animateScrollToPage(i) }; scope.launch { pages.animateScrollToPage(i) } }
        HorizontalPager(pages, Modifier.fillMaxWidth().weight(1f).testTag("deck.pages"), key = { ids.getOrElse(it) { "" } }) { i -> ids.getOrNull(i)?.let { DeckPage(it, d, pick, choose, star, change) } }
    }
}

@Composable private fun DeckWheel(d: ModelDeck, ids: List<String>, pick: DeckPick, state: PagerState, here: Int, go: (Int) -> Unit) {
    BoxWithConstraints(Modifier.fillMaxWidth().height(76.dp)) {
        HorizontalPager(state, Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = ((maxWidth - 72.dp) / 2).coerceAtLeast(0.dp)), pageSize = PageSize.Fixed(72.dp), beyondViewportPageCount = 5, verticalAlignment = Alignment.Top) { i ->
            val id = ids.getOrElse(i) { "" }; val ok = d.agent(id)?.ok ?: true; val on = i == here; val c = tint(id)
            val said = buildList {
                add(when (id) { DECK_STARS -> Msg.gpui_picker_favorites; DECK_MORE -> Msg.native_thread_permissions; else -> DeckWords.agent(id) })
                if (!ok) add(Tr.t(d.agent(id)?.why ?: "")); if (id == d.now.provider) add(Msg.model_deck_now) else if (id == pick.provider) add(Msg.model_deck_next)
            }.joinToString(", ")
            Box(Modifier.size(72.dp, 76.dp).graphicsLayer {
                // the one in the middle whole, its neighbours smaller and lower: marks on the rim of a wheel
                val far = min(abs((state.currentPage - i) + state.currentPageOffsetFraction), 4f)
                val s = 1 - min(far, 1f) * .26f; scaleX = s; scaleY = s; translationY = far * far * 1.6f * density; alpha = 1 - (far - 1.5f).coerceAtLeast(0f) * .12f
            }.clickable(interactionSource = null, indication = null, role = Role.Tab) { go(i) }.semantics(mergeDescendants = true) { contentDescription = said; selected = on }.testTag("deck.$id"), contentAlignment = Alignment.Center) {
                Box(Modifier.size(58.dp).clip(CircleShape).background(c.copy(alpha = if (!ok) .05f else if (on) .2f else .1f)).border(2.dp, if (on) c else Color.Transparent, CircleShape), contentAlignment = Alignment.Center) {
                    when (id) {
                        DECK_STARS -> Icon(Icons.Default.Star, null, Modifier.size(26.dp), dcs.primary)
                        DECK_MORE -> Icon(Icons.Default.Security, null, Modifier.size(24.dp), dcs.onSurfaceVariant)
                        else -> ProviderMark(id, 28.dp, Modifier.alpha(if (ok) 1f else .35f))
                    }
                }
                val dot = if (id == pick.provider && id != d.now.provider) dcs.primary else if (id == d.now.provider) dok else null
                if (dot != null) Box(Modifier.align(Alignment.TopEnd).padding(top = 8.dp, end = 7.dp).size(13.dp).clip(CircleShape).background(dcs.surfaceVariant).padding(2.dp).clip(CircleShape).background(dot))
            }
        }
    }
}

private fun LazyGridScope.whole(content: @Composable () -> Unit) = item(span = { GridItemSpan(maxLineSpan) }) { content() }

@Composable private fun DeckPage(id: String, d: ModelDeck, pick: DeckPick, choose: (DeckModel) -> Unit, star: (DeckModel) -> Unit, change: (DeckPick) -> Unit) {
    Box(Modifier.fillMaxSize().testTag("deck.page.$id")) {
        // the agent's mark behind its models, large and faint: where you are, without reading
        if (d.agent(id) != null) ProviderMark(id, 132.dp, Modifier.align(Alignment.TopEnd).padding(end = 14.dp).alpha(.1f))
        DeckGrid {
            val a = d.agent(id)
            when {
                id == DECK_STARS -> {
                    whole { DeckTitle(Msg.gpui_picker_favorites, if (d.stars.isNullOrEmpty()) Msg.model_favorites_none else "") }
                    items(d.stars ?: emptyList(), key = { it.key }) { m -> DeckTile(m, d, pick, mark = true, choose, star) }
                }
                id == DECK_MORE -> whole { DeckMore(d, pick, change) }
                a != null -> {
                    val n = a.models.count { it.value.isNotEmpty() }
                    whole { DeckTitle(DeckWords.agent(id), if (!a.ok || a.models.isEmpty()) "" else if (a.update.isNotEmpty()) Tr.t(a.update) else Msg.model_deck_count(n)) }
                    if (!a.ok) whole { DText(DeckWords.sentence(a.why), dcs.onSurfaceVariant, 14, Modifier.fillMaxWidth().clip(dShapeCard).background(dview).border(1.dp, dcs.outlineVariant, dShapeCard).padding(14.dp).testTag("deck.missing")) }
                    else if (!a.listed) whole { Box(Modifier.fillMaxWidth().height(80.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp) } }
                    else {
                        // the agent's own default, whole width; the models it names, side by side
                        a.models.filter { it.value.isEmpty() }.forEach { m -> whole { DeckTile(m, d, pick, mark = false, choose, star) } }
                        items(a.models.filter { it.value.isNotEmpty() }, key = { it.key }) { m -> DeckTile(m, d, pick, mark = false, choose, star) }
                    }
                }
            }
        }
    }
}

/** Two tiles side by side on a phone, more on a wide sheet, one at the largest text sizes. */
@Composable private fun DeckGrid(content: LazyGridScope.() -> Unit) {
    val big = LocalDensity.current.fontScale > 1.45f
    LazyVerticalGrid(if (big) GridCells.Fixed(1) else GridCells.Adaptive(148.dp), Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 14.dp, end = 14.dp, top = 4.dp, bottom = 18.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(10.dp), content = content)
}

@Composable private fun DeckTitle(title: String, sub: String) = Column {
    DText(title, dcs.onSurface, 24, Modifier.semantics { heading() }, bold = true, lines = 1)
    if (sub.isNotEmpty()) DText(sub, dcs.onSurfaceVariant, 12)
}

@Composable private fun DeckTile(m: DeckModel, d: ModelDeck, pick: DeckPick, mark: Boolean, choose: (DeckModel) -> Unit, star: (DeckModel) -> Unit) {
    val now = m.key == d.now.key; val picked = !now && m.key == pick.key
    val starred = if (d.stars == null || m.value.isEmpty()) null else d.starred(m)
    val sub = if (m.ok) Tr.t(m.sub) else DeckWords.sentence(m.why)
    val said = listOfNotNull(if (mark) DeckWords.agent(m.provider) else null, DeckWords.name(m), sub.ifEmpty { null }, if (now) Msg.model_deck_now else if (picked) Msg.model_deck_next else null).joinToString(", ")
    Box(Modifier.fillMaxWidth().clip(dShapeCard).background(dview.copy(alpha = .82f)).background(if (picked) dcs.primary.copy(alpha = .14f) else Color.Transparent)
        .border(if (picked || now) 2.dp else 1.dp, if (picked) dcs.primary else if (now) dok else dcs.outlineVariant, dShapeCard)) {
        Column(Modifier.fillMaxWidth().heightIn(min = if (m.value.isEmpty()) 60.dp else 88.dp).clickable(enabled = m.ok, role = Role.Button) { choose(m) }.semantics(mergeDescendants = true) { selected = picked }.testTag("pick.model.${m.key}").padding(12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Column(Modifier.clearAndSetSemantics { contentDescription = streamed(said) }, verticalArrangement = Arrangement.spacedBy(3.dp)) {
                if (mark || now || picked) Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (mark) ProviderMark(m.provider, 16.dp)
                    if (now) DeckTag(Msg.model_deck_now, dok) else if (picked) DeckTag(Msg.model_deck_next, dcs.primary)
                }
                DText(streamed(DeckWords.name(m)), if (m.ok) dcs.onSurface else dfaint, 16, Modifier.padding(end = if (starred == null) 0.dp else 26.dp), bold = true, lines = 2)
                if (sub.isNotEmpty()) { if (m.ok && ' ' !in sub) DMono(streamed(sub), dcs.onSurfaceVariant, 11) else DText(streamed(sub), dcs.onSurfaceVariant, 12, lines = 3) }
            }
        }
        if (starred != null) IconButton({ star(m) }, Modifier.align(Alignment.TopEnd).size(48.dp).testTag("star.${m.key}")) {
            Icon(if (starred) Icons.Default.Star else Icons.Default.StarBorder, (if (starred) Msg.gpui_picker_favorite_remove else Msg.gpui_picker_favorite_add) + ", " + DeckWords.name(m), Modifier.size(19.dp), if (starred) dcs.primary else dfaint)
        }
    }
}
@Composable private fun DeckTag(w: String, c: Color) = DMono(w, c, 10, Modifier.clip(CircleShape).background(c.copy(alpha = .15f)).padding(horizontal = 6.dp, vertical = 2.dp), bold = true)

/** Every agent's models the words match. */
@Composable private fun DeckResults(d: ModelDeck, pick: DeckPick, query: String, choose: (DeckModel) -> Unit, star: (DeckModel) -> Unit) {
    val found = remember(d, query) {
        d.agents.filter { it.ok }.map { a -> a to a.models.filter { m -> ModelFilter.matches(query, m.value, DeckWords.name(m), m.sub, a.id, DeckWords.agent(a.id)) } }.filter { it.second.isNotEmpty() }
    }
    DeckGrid {
        if (found.isEmpty()) whole { DText(Msg.gpui_nothing_matches, dcs.onSurfaceVariant, 14, Modifier.testTag("picker.none")) }
        found.forEach { (a, models) ->
            whole { Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) { ProviderMark(a.id, 16.dp); DText(DeckWords.agent(a.id), dcs.onSurface, 14, bold = true) } }
            items(models, key = { it.key }) { m -> DeckTile(m, d, pick, mark = false, choose, star) }
        }
    }
}

/** Approvals, the account and what it has left: part of the draft as the model is. */
@Composable private fun DeckMore(d: ModelDeck, pick: DeckPick, change: (DeckPick) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
    @Composable fun row(r: DeckRow, action: String, on: Boolean, now: Boolean, press: () -> Unit) {
        val moved = on && !now; val sub = if (r.ok) r.note else r.why
        Row(Modifier.fillMaxWidth().clip(dShapeCard).background(dview).background(if (moved) dcs.primary.copy(alpha = .14f) else Color.Transparent).border(if (moved) 2.dp else 1.dp, if (moved) dcs.primary else dcs.outlineVariant, dShapeCard)
            .clickable(enabled = r.ok, role = Role.RadioButton, onClick = press).semantics { selected = on }.heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 8.dp).testTag("pick.$action.${r.value}"), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) { DText(streamed(Tr.t(r.label)), if (r.ok) dcs.onSurface else dfaint, 15); if (sub.isNotEmpty()) DText(streamed(Tr.t(sub)), dcs.onSurfaceVariant, 12) }
            if (on) Icon(Icons.Default.Check, null, Modifier.size(18.dp), if (moved) dcs.primary else dok)
        }
    }
    if (d.approvals.isNotEmpty()) { DText(Msg.native_thread_permissions, dcs.onSurface, 18, Modifier.semantics { heading() }, bold = true); d.approvals.forEach { r -> row(r, "runtime", r.value == pick.runtime, r.value == d.now.runtime) { change(pick.copy(runtime = r.value)) } } }
    // another agent brings its own account
    if (pick.provider == d.now.provider) {
        if (d.accounts.isNotEmpty()) { DText(Msg.android_account, dcs.onSurface, 18, Modifier.padding(top = 8.dp).semantics { heading() }, bold = true); d.accounts.forEach { r -> row(r, "account", r.value == pick.account, r.value == d.now.account) { change(pick.copy(account = r.value)) } } }
        if (d.usage.isNotEmpty()) { DText(Tr.t("Usage"), dcs.onSurface, 18, Modifier.padding(top = 8.dp).semantics { heading() }, bold = true); d.usage.forEach { r -> DText(streamed(Tr.t(r.label)), dcs.onSurfaceVariant, 13) } }
    }
}

/** [low]: a phone on its side, no height for one card over the other. [pick] as asked; what would be set is the deck's `settled`. [slim]: the keyboard is up, only the line with Set. */
@Composable private fun DeckDock(d: ModelDeck, pick: DeckPick, running: Boolean, busy: Boolean, err: String, slim: Boolean, beside: Boolean, low: Boolean, modifier: Modifier, change: (DeckPick) -> Unit, set: () -> Unit) {
    val to = d.settled(pick); val now = d.settled(d.now); val moved = d.changed(pick); val waits = running && to.provider != now.provider; val big = LocalDensity.current.fontScale > 1.45f
    Column(modifier.background(dcs.surfaceContainerHigh)) { DLine(); Column(Modifier.fillMaxWidth().then(if (beside) Modifier.weight(1f) else Modifier.animateContentSize()).padding(start = 14.dp, end = 14.dp, top = 10.dp, bottom = 10.dp).testTag("picker.dock"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        val m = d.model(to)
        if (!slim && m != null) {
            val ramp: @Composable (Modifier) -> Unit = { mod ->
                if (m.efforts.isEmpty()) Box(mod.heightIn(min = 62.dp), contentAlignment = Alignment.CenterStart) { DText(Msg.gpui_picker_no_effort(DeckWords.agent(m.provider)), dfaint, 13) }
                else DeckRamp(m.efforts, to.effort, mod) { change(pick.copy(effort = it)) }
            }
            val dial: @Composable () -> Unit = { if (m.speeds.isNotEmpty()) SpeedDial(m.speeds, to.speed) { change(pick.copy(speed = it)) } }
            if (big || beside) { ramp(Modifier.fillMaxWidth()); dial() } else Row(horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.Bottom) { ramp(Modifier.weight(1f)); dial() }
        }
        if (err.isNotEmpty()) DText(Tr.t(err), dcs.error, 13, Modifier.testTag("picker.error")) else if (waits) DText(Msg.model_deck_busy, dwarn, 13, Modifier.testTag("picker.busy"))
        val press: @Composable (Modifier) -> Unit = { mod ->
            val on = moved && !waits && !busy
            Box(mod.clip(dShape).background(if (on) dcs.primary else Color.Transparent).border(1.dp, if (on) dcs.primary else dcs.outlineVariant, dShape).clickable(enabled = on, role = Role.Button, onClick = set).widthIn(min = 72.dp).heightIn(min = 54.dp).testTag("picker.set"), contentAlignment = Alignment.Center) {
                if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) else DText(Msg.common_set, if (on) dcs.onPrimary else dfaint, 15, bold = true, lines = 1)
            }
        }
        if (beside) Spacer(Modifier.weight(1f))
        if (beside && !low) {
            DeckSide(d, now, to, Msg.model_deck_now, dok, false, Modifier.fillMaxWidth().testTag("picker.now"))
            if (moved) DeckSide(d, to, to, Msg.model_deck_next, dcs.primary, true, Modifier.fillMaxWidth().testTag("picker.next"))
            press(Modifier.fillMaxWidth())
        } else if (big || beside) { // (the two stay side by side, or nothing is left for the models)
            Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                DeckSide(d, now, to, Msg.model_deck_now, dok, false, Modifier.weight(1f).fillMaxHeight().testTag("picker.now"))
                if (moved) DeckSide(d, to, to, Msg.model_deck_next, dcs.primary, true, Modifier.weight(1f).fillMaxHeight().testTag("picker.next"))
            }
            press(Modifier.fillMaxWidth())
        }
        else Row(Modifier.height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            DeckSide(d, now, to, Msg.model_deck_now, dok, false, Modifier.weight(1f).fillMaxHeight().testTag("picker.now"))
            if (moved) {
                Icon(Icons.AutoMirrored.Filled.ArrowForward, null, Modifier.size(15.dp), dcs.primary)
                DeckSide(d, to, to, Msg.model_deck_next, dcs.primary, true, Modifier.weight(1f).fillMaxHeight().testTag("picker.next"))
            }
            press(Modifier.fillMaxHeight())
        }
    } }
}

/** One side of the swap: whose model, which, and how hard it thinks; the approvals when they change. */
@Composable private fun DeckSide(d: ModelDeck, p: DeckPick, to: DeckPick, cap: String, c: Color, moved: Boolean, modifier: Modifier) {
    val approval = if (to.runtime != d.now.runtime) d.approvals.firstOrNull { it.value == p.runtime }?.let { Tr.t(it.label) } else null
    val name = DeckWords.title(d, p); val under = listOfNotNull(DeckWords.rest(d, p).ifEmpty { null }, approval).joinToString(" · ")
    val said = streamed(listOf(cap, DeckWords.agent(p.provider), name, under).filter { it.isNotEmpty() }.joinToString(", "))
    Column(modifier.clip(dShape).background(if (moved) c.copy(alpha = .14f) else dview).border(1.dp, if (moved) c else dcs.outlineVariant, dShape).heightIn(min = 54.dp).padding(horizontal = 10.dp, vertical = 5.dp).clearAndSetSemantics { contentDescription = said }, verticalArrangement = Arrangement.Center) {
        Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) { ProviderMark(p.provider, 12.dp); DMono(cap, c, 10, bold = true) }
        DText(streamed(name), dcs.onSurface, 14, bold = true, lines = 1)
        if (under.isNotEmpty()) DText(streamed(under), dcs.onSurfaceVariant, 11, lines = 1)
    }
}

/** Effort as a ramp: one step for each level the model takes, a finger slides along it. "Auto", the model's own, is the ring before the first step. */
@Composable private fun DeckRamp(levels: List<DeckOption>, at: String, modifier: Modifier, pick: (String) -> Unit) {
    val n = levels.size; val i = levels.indexOfFirst { it.value == at }.coerceAtLeast(0)
    val now by rememberUpdatedState(i); val picked by rememberUpdatedState(pick)
    fun go(j: Int) { val k = j.coerceIn(0, n - 1); if (k != now) picked(levels[k].value) }
    val word = DeckWords.level(levels[i].value, levels[i].label)
    Column(modifier, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(Modifier.clearAndSetSemantics {}, horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) { DText(Msg.native_thread_effort, dcs.onSurfaceVariant, 12, lines = 1); DText(word, dcs.primary, 14, bold = true, lines = 1) }
        Row(Modifier.fillMaxWidth().height(44.dp)
            .pointerInput(levels) { detectTapGestures { go((it.x / size.width * n).toInt()) } }
            .pointerInput(levels) { detectHorizontalDragGestures { c, _ -> c.consume(); go((c.position.x / size.width * n).toInt()) } }
            .semantics { contentDescription = Msg.native_thread_effort; stateDescription = word; progressBarRangeInfo = ProgressBarRangeInfo(i.toFloat(), 0f..(n - 1).coerceAtLeast(1).toFloat(), (n - 2).coerceAtLeast(0)); setProgress { go(it.roundToInt()); true } }
            .testTag("pick.effort"), verticalAlignment = Alignment.Bottom) {
            levels.forEachIndexed { j, l ->
                Box(Modifier.weight(1f), contentAlignment = Alignment.BottomCenter) {
                    if (l.value.isEmpty()) Box(Modifier.padding(bottom = 2.dp).size(16.dp).border(if (i == j) 5.dp else 2.dp, if (i == j) dcs.primary else dfaint, CircleShape))
                    else Box(Modifier.fillMaxWidth().padding(horizontal = 2.dp).height((10 + 34f * j / (n - 1).coerceAtLeast(1)).dp).clip(RoundedCornerShape(4.dp)).background(if (j <= i) dcs.primary.copy(alpha = .45f + .55f * j / (n - 1).coerceAtLeast(1)) else dcs.outlineVariant))
                }
            }
        }
    }
}
