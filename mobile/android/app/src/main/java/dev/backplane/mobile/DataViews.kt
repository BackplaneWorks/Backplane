package dev.backplane.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.ui.composed
import androidx.compose.ui.input.key.*
import androidx.compose.animation.core.animateFloat
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Reply
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.zIndex
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.collectIndexed
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch

// Screens for the data/1 app, in the desktop client's language (native/gpui): flat panels on the same tokens, a state dot per thread; on a phone the controls are rounded (dShape, dShapeCard) and interface text is the system face (DText), mono stays for code, paths and small labels (DMono).
internal val dcs @Composable get() = MaterialTheme.colorScheme
private val dlight @Composable get() = dcs.background.luminance() > .5f
internal val dok @Composable get() = Color(if (dlight) 0xFF1C8550 else 0xFF58C28A)
internal val dwarn @Composable get() = Color(if (dlight) 0xFF9A6700 else 0xFFE3B341)
internal val dfaint @Composable get() = Color(if (dlight) 0xFF72777F else 0xFF5C6473)
internal val dview @Composable get() = Color(if (dlight) 0xFFF5F4EF else 0xFF08090B)
internal val dinput @Composable get() = Color(if (dlight) 0xFF7446D0 else 0xFFB48CFF)
// a thread's activity, one colour each (native/gpui/src/ui.rs `side_thread`): green working; red wanting the person or failed; grey otherwise
/** A row's dot as the desktop's sidebar draws it (gpui siderow.rs `dot_of`): the hub's word for the thread (`status`) picks the colour and the shape; finished is the
 *  green dot (a turn done, not yet settled: ready for you to look at). An older hub sends no word: the turn's state decides. */
internal data class DotLook(val color: Color, val round: Boolean, val hollow: Boolean)
@Composable internal fun dotOf(t: DThread): DotLook = when (t.status) {
    "blocked" -> DotLook(dcs.error, false, false)
    "failed" -> DotLook(dcs.error, false, true)
    "stalled" -> DotLook(dwarn, false, false)
    "active", "working" -> DotLook(dcs.primary, true, false)
    "waiting", "monitoring" -> DotLook(dcs.primary.copy(alpha = .55f), true, true)
    "finished" -> DotLook(dok, true, false)
    "" -> when (t.state) { "working" -> DotLook(dcs.primary, true, false); "asking" -> DotLook(dcs.error, false, false); "failed" -> DotLook(dcs.error, false, true); else -> DotLook(dfaint, true, false) }
    else -> DotLook(dfaint, true, false)
}
@Composable internal fun StatusDot(t: DThread, size: Int = 7) {
    val d = dotOf(t); val shape = if (d.round) androidx.compose.foundation.shape.CircleShape else RectangleShape
    Box(Modifier.size(size.dp).then(if (d.hollow) Modifier.border(BorderStroke(1.5.dp, d.color), shape) else Modifier.background(d.color, shape)).testTag("dot.${t.status.ifEmpty { t.state }}"))
}
/** The protocol word (English), drawn through [statusLabel]. */
internal fun dStateWord(s: String) = when (s) { "working" -> "working"; "asking" -> "needs you"; "failed" -> "failed"; else -> "inactive" }
/** A thread state word in the app's language. */
internal fun statusLabel(w: String) = when (w) { "working" -> Msg.android_state_working; "needs you" -> Msg.state_needsyou; "failed" -> Msg.state_failed; "inactive" -> Msg.android_state_inactive; "finished" -> Msg.android_state_finished; "settled" -> Msg.android_state_settled; "stalled" -> Msg.android_state_stalled; "waiting" -> Msg.state_waiting; "monitoring" -> Msg.android_state_monitoring; else -> Tr.t(w) }
/** The STATE strip's word: the hub's (`status`) when it sends one, as the desktop's header says it; else the turn's. */
internal fun dStatusWord(t: DThread) = when (t.status) { "" -> dStateWord(t.state); "active" -> "working"; "blocked" -> "needs you"; else -> t.status }
/** A message's time: the clock today, the day too on another (and the year when it differs from the current local year). */
internal fun dStamp(ms: Long): String = HubSays.stamp(ms)
internal fun dAgo(ms: Long): String {
    val s = (System.currentTimeMillis() - ms) / 1000
    return when { ms <= 0 -> ""; s < 60 -> Msg.android_ago_now; s < 3600 -> Msg.android_ago_m(s / 60); s < 86400 -> Msg.android_ago_h(s / 3600); else -> Msg.android_ago_d(s / 86400) }
}
@Composable internal fun DMono(t: String, c: Color = dcs.onSurfaceVariant, size: Int = 11, modifier: Modifier = Modifier, bold: Boolean = false, lines: Int = 1) =
    Text(streamed(t), modifier, color = c, fontFamily = BpMono, fontSize = size.sp, fontWeight = if (bold) FontWeight.Bold else FontWeight.Normal, maxLines = lines, overflow = TextOverflow.Ellipsis)
/** Interface text (titles, sentences, labels of controls) in the system face; [DMono] stays for code, paths, ids, meta lines and the small uppercase labels. */
@Composable internal fun DText(t: String, c: Color = dcs.onSurface, size: Int = 14, modifier: Modifier = Modifier, bold: Boolean = false, lines: Int = Int.MAX_VALUE) =
    // one line keeps the theme's line height (rows stay as tall as they were); a paragraph reads closer, as the settings' notes do
    Text(streamed(t), modifier, color = c, fontFamily = BpUi, fontSize = size.sp, fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal, maxLines = lines, overflow = TextOverflow.Ellipsis,
        lineHeight = if (lines == 1) androidx.compose.ui.unit.TextUnit.Unspecified else (size + 5).sp)
@Composable internal fun DDot(c: Color, size: Int = 6) = Box(Modifier.size(size.dp).background(c))
@Composable internal fun DLine() = Box(Modifier.fillMaxWidth().height(1.dp).background(dcs.outlineVariant))

private sealed interface Page { object Improve : Page; object Focus : Page; data class Room(val room: DataClient.Room) : Page; data class Viewer(val id: String, val file: String = "", val line: Int = 0, val from: Page? = null) : Page; object Home : Page; data class Hub(val from: Page) : Page; data class Thread(val id: String, val from: Page? = null) : Page; data class Swarm(val room: String) : Page; data class Sub(val id: String, val key: String) : Page; object Settings : Page; data class SettingsSub(val section: SettingsSectionId, val highlightRow: String? = null) : Page; data class Folders(val clone: CloneAsk? = null) : Page; data class New(val project: String) : Page; object Accounts : Page; object Mcp : Page; data class Term(val key: String, val from: Page) : Page; data class Terms(val project: String?, val from: Page) : Page; data class Account(val id: String, val start: Boolean, val n: Long = System.nanoTime()) : Page }

/** The thread a page was opened over, which Back returns to; none for a page of its own. */
private fun Page.over(): String? = when (this) {
    is Page.Thread -> id
    is Page.Viewer -> from?.over() ?: id
    is Page.Sub -> id
    is Page.Hub -> from.over()
    is Page.Term -> from.over()
    is Page.Terms -> from.over()
    else -> null
}

@Composable
fun DataRoot() {
    var page by remember {
        mutableStateOf<Page>(
            DataClient.openFromIntent?.let { if (DataClient.openViewerTab != null) Page.Viewer(it) else Page.Thread(it) }
                ?: DataClient.activeRoute.takeIf { it.kind == "thread" && it.threadId.isNotEmpty() }?.let { Page.Thread(it.threadId) }
                ?: Page.Home,
        )
    }
    // The reader's place is kept under a page opened over the thread (the viewer, a terminal), for Back. Any other way in opens at the newest message.
    LaunchedEffect(page) { DataClient.readingPlace.keepFor(page.over()) }
    // Persist active top-level route (Home vs Thread) so cold launch restores the last open conversation with zero flash.
    LaunchedEffect(page) {
        when (val p = page) {
            is Page.Thread -> DataClient.setActiveRoute("thread", p.id, DataClient.activeRoute.homeTab)
            Page.Home -> DataClient.setActiveRoute("home", "", DataClient.activeRoute.homeTab)
            else -> {}
        }
    }
    // If the active thread was deleted while offline (in either shell.sync or thread.open reply order), return cleanly to Home.
    LaunchedEffect(DataClient.closedDeletedThread) {
        val gone = DataClient.closedDeletedThread ?: return@LaunchedEffect
        DataClient.closedDeletedThread = null
        val cur = page
        if ((cur is Page.Thread && cur.id == gone) || (cur is Page.Viewer && cur.id == gone) || (cur is Page.Sub && cur.id == gone)) {
            page = Page.Home
        }
    }
    // an expired sign-in's alert: that account, its sign-in started
    LaunchedEffect(DataClient.openAccount) { DataClient.openAccount?.let { page = Page.Account(it, true); DataClient.openAccount = null } }
    LaunchedEffect(DataClient.openAccounts) { if (DataClient.openAccounts) { DataClient.openAccounts = false; page = Page.Accounts } }
    LaunchedEffect(DataClient.openSettings) { if (DataClient.openSettings) { DataClient.openSettings = false; page = Page.Settings } }
    LaunchedEffect(DataClient.openSettingsSection, DataClient.pushNavSeq) {
        DataClient.openSettingsSection?.let { sec ->
            DataClient.openSettingsSection = null
            page = SettingsSectionId.canonical(sec)?.let { Page.SettingsSub(it) } ?: Page.Settings
        }
    }
    LaunchedEffect(DataClient.openRoomFromIntent, DataClient.pushNavSeq) {
        DataClient.openRoomFromIntent?.let { rid ->
            DataClient.openRoomFromIntent = null
            if (SwarmParse.linkOpensBoard(false, rid, Swarms.all.map { it.id })) {
                page = Page.Swarm(rid)
            } else {
                DataClient.openLink("backplane://room/$rid", "")
            }
        }
    }
    LaunchedEffect(DataClient.openSubFromIntent, DataClient.pushNavSeq, DataClient.features) {
        DataClient.openSubFromIntent?.let { (tid, key) ->
            // The capabilities may still be on their way after a cold launch.
            if (DataClient.features.isEmpty()) { page = Page.Thread(tid); return@LaunchedEffect }
            DataClient.openSubFromIntent = null
            page = if (DataClient.has("subview")) Page.Sub(tid, key) else Page.Thread(tid)
        }
    }
    LaunchedEffect(DataClient.openFromIntent, DataClient.pushNavSeq) {
        DataClient.openFromIntent?.let {
            DataClient.readingPlace.keepFor(null)
            if ((page as? Page.Thread)?.id == it && DataClient.pendingAsk.isEmpty() && DataClient.pendingMsg.isEmpty()) DataClient.newest++
            page = if (DataClient.openViewerTab != null) Page.Viewer(it) else Page.Thread(it)
            DataClient.openFromIntent = null
        }
    }
    // a link the hub resolved (DataLinks.kt): its screen
    LaunchedEffect(DataClient.openAddProject) { if (DataClient.openAddProject) { DataClient.openAddProject = false; page = Page.Folders() } }
    // /project <address>: Add project on Clone from git with it
    LaunchedEffect(Clones.ask) { Clones.ask?.let { page = Page.Folders(it); Clones.ask = null } }
    LaunchedEffect(DataClient.linkTarget) {
        val t = DataClient.linkTarget ?: return@LaunchedEffect
        DataClient.linkTarget = null
        when (t.kind) {
            LinkTarget.Kind.THREAD -> {
                DataClient.readingPlace.keepFor(null)
                if ((page as? Page.Thread)?.id == t.id && DataClient.pendingMsg.isEmpty()) DataClient.newest++
                page = Page.Thread(t.id)
            }
            LinkTarget.Kind.FILE -> page = Page.Viewer(t.id, t.path, t.line, from = page)
            // (a project's page left open over the list would stay in front of the project the link names: the list shows, that project lit)
            LinkTarget.Kind.PROJECT -> { DataClient.focusProject = t.id; homeSecPage = null; page = Page.Home }
            LinkTarget.Kind.SETTINGS -> page = if (t.id == "accounts") Page.Accounts else SettingsSectionId.canonical(t.id)?.let { Page.SettingsSub(it) } ?: Page.Settings
            LinkTarget.Kind.ROOM -> {
                // a swarm's page is its room's: as the hub's link.resolve says (`swarm`), else as the swarm list knows it (loaded once if it does not yet)
                if (!t.swarm && Swarms.on() && !Swarms.isSwarm(t.id)) Swarms.load()
                if (SwarmParse.linkOpensBoard(t.swarm, t.id, Swarms.all.map { it.id })) { page = Page.Swarm(t.id); return@LaunchedEffect }
                if (DataClient.rooms.none { it.id == t.id }) runCatching { DataClient.loadBots() }
                DataClient.rooms.firstOrNull { it.id == t.id }?.let { page = Page.Room(it) } ?: DataClient.say(Msg.android_room_gone)
            }
        }
    }
    var demoMode by remember { mutableStateOf(false) }
    val baseDensity = androidx.compose.ui.platform.LocalDensity.current
    val scaledDensity = remember(baseDensity, AppSettings.textSize) {
        androidx.compose.ui.unit.Density(baseDensity.density, AppSettings.textScaleFactor(AppSettings.textSize, baseDensity.fontScale))
    }
    val editorNotices = remember(page, DataClient.usingKey) { SnackbarHostState() }
    CompositionLocalProvider(androidx.compose.ui.platform.LocalDensity provides scaledDensity, LocalShares provides rememberShares(), LocalEditorNotices provides editorNotices) {
    LaunchedEffect(DataClient.usingKey, DataClient.streamer, DataClient.conn) {
        DataClient.loadStreamerNames()
    }
    ShareOrigin { page }
    ShareOrigin { DataClient.usingKey to (DataClient.needsRepair || DataClient.adding) }
    Box(Modifier.fillMaxSize().background(dcs.background).windowInsetsPadding(WindowInsets.safeDrawing)) {
        if (demoMode && (DataClient.link == null || DataClient.needsRepair) && !DataClient.adding) {
            DemoWorkspaceScreen { demoMode = false }
        } else if (DataClient.link == null || DataClient.needsRepair || DataClient.adding) {
            if (DataClient.adding && DataClient.link != null) BackHandler { DataClient.adding = false }
            OnboardingScreen(
                repair = DataClient.needsRepair,
                adding = DataClient.adding,
                trackShares = true,
                onDemo = if (!DataClient.adding) ({ demoMode = true }) else null,
                onDone = { DataClient.adding = false },
            )
        }
        else CompositionLocalProvider(LocalTermOpen provides { k: String -> page = Page.Term(k, page.let { if (it is Page.Term) it.from else it }) }, LocalTermsOpen provides { pr: String? -> page = Page.Terms(pr, page) }) { when (val p = page) {
            Page.Home -> HomeScreen({ page = Page.Thread(it) }, { page = Page.Settings }, { page = Page.Hub(Page.Home) }, { page = Page.Folders() }, { page = Page.New(it) }, { page = Page.Swarm(it) }, { id, file -> page = Page.Viewer(id, file) }, onFocus = { page = Page.Focus }) { page = Page.Room(it) }
            Page.Focus -> { BackHandler { page = Page.Home }; FocusScreen { page = Page.Home } }
            is Page.Term -> {
                val close = { Terms.closeMachine(p.key); page = p.from }
                BackHandler(onBack = close)
                key(p.key) { TermFull(p.key, Msg.palette_terminal, close) }
            }
            is Page.Terms -> { BackHandler { page = p.from }; TermsScreen(p.project, { page = p.from }) { page = Page.Term(it, p) } }
            is Page.Viewer -> {
                val backPage = p.from ?: if (p.id.startsWith("project-home-")) Page.Home else Page.Thread(p.id)
                BackHandler { page = backPage }
                val viewerThread = DataClient.threads.firstOrNull { it.id == p.id }
                    // a project's own viewer (the project page's Board / Schematic / 3D / Files): no thread, the project's folder
                    ?: p.id.removePrefix("project-home-").takeIf { p.id.startsWith("project-home-") && it.isNotEmpty() }?.let { pid -> DThread(id = p.id, project = pid, title = DataClient.projects.firstOrNull { it.id == pid }?.title ?: pid, state = "idle", updatedAt = 0L, pinned = false, settled = false, archived = false, provider = "", model = "", preview = "", waiting = 0) }
                    ?: if (p.file.isNotEmpty()) DThread(id = p.id, project = "", title = p.file.substringAfterLast('/'), state = "idle", updatedAt = 0L, pinned = false, settled = false, archived = false, provider = "", model = "", preview = "", waiting = 0) else null
                viewerThread?.let { ViewerScreen(it, p.file, p.line) { page = backPage } }
                ?: Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator() } } // never a blank page while the thread list comes
            is Page.Room -> { BackHandler { page = Page.Home }; RoomScreen(p.room) { page = Page.Home } }
            is Page.Thread -> { BackHandler { page = p.from ?: Page.Home }; CompositionLocalProvider(LocalEditorThread provides p.id, LocalOpenSub provides { k -> page = Page.Sub(p.id, k) }) { ThreadScreen(p.id, { page = Page.Viewer(p.id) }, { page = Page.Hub(p) }, { page = Page.Thread(it) }, { page = Page.Settings }, openProject = { row -> homeSecPage = DataClient.usingKey to row; page = Page.Home }) { page = p.from ?: Page.Home } } }
            is Page.Swarm -> { BackHandler { page = Page.Home }; SwarmScreen(p.room, { page = Page.Home }, openProject = { row -> homeSecPage = DataClient.usingKey to row; page = Page.Home }) { page = Page.Thread(it, p) } }
            is Page.Sub -> { BackHandler { page = Page.Thread(p.id) }; SubScreen(p.id, p.key) { page = Page.Thread(p.id) } }
            Page.Settings -> { BackHandler { page = Page.Home }; SettingsIndexScreen(back = { page = Page.Home }, openSection = { sec, hl -> page = Page.SettingsSub(sec, hl) }, openAccounts = { page = Page.Accounts }) }
            is Page.SettingsSub -> { BackHandler { page = Page.Settings }; SettingsSubScreen(section = p.section, highlightRow = p.highlightRow, back = { page = Page.Settings }, home = { page = Page.Home }, hub = { page = Page.Hub(p) }, mcp = { page = Page.Mcp }, improve = { page = Page.Improve }) }
            Page.Mcp -> { BackHandler { page = Page.Settings }; McpScreen { page = Page.Settings } }
            Page.Accounts -> { BackHandler { page = Page.Settings }; AccountsScreen({ page = Page.Settings }) { page = Page.Account(it, false) } }
            is Page.Account -> { BackHandler { page = Page.Accounts }; key(p) { AccountScreen(p.id, p.start, { page = Page.Accounts }) { page = Page.Account(it, false) } } } // each opening its own screen: an alert's tap reads the account afresh and starts the sign-in
            is Page.Hub -> { BackHandler { page = p.from }; HubScreen { page = p.from } }
            Page.Improve -> { BackHandler { page = Page.Settings }; ImproveScreen { page = Page.Settings } }
            is Page.Folders -> { BackHandler { page = Page.Home }; key(p) { FolderScreen(p.clone, { page = Page.Home }, { page = Page.New(it) }) { t -> page = if (t != null) Page.Thread(t) else Page.Home } } }
            is Page.New -> { BackHandler { page = Page.Home }; NewThreadScreen(p.project, { page = Page.Home }) { page = Page.Thread(it) } }
        } }
        DataClient.askLink?.let { AskPair(it) }
        DownloadStrip()
        LinkNote()
        NewFolderAsk()
        if (!DataClient.streamer && page !is Page.Thread) SnackbarHost(editorNotices, Modifier.align(Alignment.BottomCenter).padding(12.dp))
    }
    }
}

@Composable
internal fun DBar(
    title: String,
    back: (() -> Unit)?,
    titleMenu: (@Composable ColumnScope.(dismiss: () -> Unit) -> Unit)? = null,
    subtitle: String? = null,
    onSubtitleClick: (() -> Unit)? = null,
    subtitleTag: String = "",
    showDivider: Boolean = true,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    // Stay above scrolling siblings (LazyColumn/ScrollView) so clipped list items
    // never occlude top bar buttons in draw or Compose accessibility bounds.
    Column(Modifier.zIndex(1f).background(dcs.surfaceVariant)) {
        // The project link needs its own full line at larger font scales.
        val barHeight = if (subtitle.isNullOrEmpty()) Modifier.height(48.dp) else Modifier.heightIn(min = 48.dp)
        Row(Modifier.fillMaxWidth().then(barHeight).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            if (back != null) IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, Msg.tour_back, tint = dcs.onSurfaceVariant) } else { Spacer(Modifier.width(10.dp)); BrandMark(DataClient.conn == DataClient.Conn.ONLINE); Spacer(Modifier.width(8.dp)) }
            if (titleMenu == null) {
                if (!subtitle.isNullOrEmpty()) {
                    Column(Modifier.weight(1f).padding(vertical = 2.dp), verticalArrangement = Arrangement.Center) {
                        Text(streamed(title.ifEmpty { Msg.thread_new }), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Row(
                            Modifier
                                .let { m -> if (onSubtitleClick != null) m.clickable(onClick = onSubtitleClick) else m }
                                .let { m -> if (subtitleTag.isNotEmpty()) m.testTag(subtitleTag) else m },
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                streamed(subtitle),
                                color = if (onSubtitleClick != null) dcs.primary else dcs.onSurfaceVariant,
                                fontFamily = BpUi,
                                fontSize = 11.sp,
                                lineHeight = 16.sp,
                                fontWeight = if (onSubtitleClick != null) FontWeight.Medium else FontWeight.Normal,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f, fill = false),
                            )
                            if (onSubtitleClick != null) {
                                Icon(Icons.Default.ChevronRight, Msg.web_home_open, tint = dcs.primary, modifier = Modifier.size(12.dp))
                            }
                        }
                    }
                } else {
                    Text(streamed(title.ifEmpty { Msg.thread_new }), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            else {
                var open by remember { mutableStateOf(false) }
                Box(Modifier.weight(1f)) {
                    Row(Modifier.clickable { open = true }.padding(vertical = 12.dp).testTag("home.hub"), verticalAlignment = Alignment.CenterVertically) {
                        Text(streamed(title), color = dcs.onSurface, fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                        Spacer(Modifier.width(4.dp)); Icon(Icons.Default.ArrowDropDown, null, tint = dcs.onSurfaceVariant)
                    }
                    DropdownMenu(open, { open = false }) { titleMenu { open = false } }
                }
            }
            if (DataClient.streamer) StreamerBadge(streamed(title.ifEmpty { Msg.thread_new }), titleMenu != null || !subtitle.isNullOrBlank())
            trailing()
        }
        if (showDivider) DLine()
    }
}

@Composable
private fun BoxScope.ConnOverlayPill(hub: () -> Unit) {
    val hasCached = DataClient.listsLoaded || DataClient.sections.isNotEmpty() || DataClient.projects.isNotEmpty() || DataClient.threads.isNotEmpty()
    if (!hasCached || DataClient.conn == DataClient.Conn.ONLINE || DataClient.restartText != null) return
    val connecting = DataClient.conn == DataClient.Conn.CONNECTING
    Row(
        Modifier
            .align(Alignment.BottomCenter)
            .padding(bottom = 10.dp)
            .background(dcs.surfaceContainerHigh, CircleShape)
            .border(BorderStroke(1.dp, dcs.outlineVariant), CircleShape)
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .testTag(if (connecting) "conn.reconnecting" else "conn.strip"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        DDot(if (connecting) dwarn else dcs.error, 6); Spacer(Modifier.width(6.dp))
        DMono(
            if (connecting) Msg.mobile_conn_reconnecting else Msg.android_conn_offline,
            dcs.onSurfaceVariant,
            11,
            modifier = Modifier.widthIn(max = 220.dp),
        )
        if (!connecting) {
            Spacer(Modifier.width(8.dp))
            DMono(Msg.android_hub, dcs.primary, 11, Modifier.testTag("conn.hub").clickable(onClick = hub).padding(horizontal = 2.dp), bold = true)
        }
    }
}

@Composable
private fun ConnBanner(hub: () -> Unit, settings: () -> Unit, showOffers: Boolean = true) {
    MigrateBanner()
    HubBanner(hub)
    (DataClient.presence?.let { it.line() } ?: DataClient.home?.takeIf { DataClient.presence == null }?.awayLine())?.let { (line, isErr) ->
        val prog = DataClient.presence?.moveProgress ?: DataClient.home?.moving?.progress
        Column(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp).testTag("home.away")) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                // the whole sentence, wrapped: a move that failed says why and what to do, and that is the part an ellipsis would cut
                DMono(line, if (isErr) dcs.error else dcs.onSurfaceVariant, 12, Modifier.weight(1f), lines = 8)
                // the hub offers it on a line that can be put away (a move that failed): pressed, the hub clears it for every client
                if (DataClient.presence?.offers("dismiss") == true) Box(Modifier.size(40.dp).clickable { DataClient.presenceAct("dismiss") }.testTag("home.away.dismiss"), contentAlignment = Alignment.Center) {
                    Icon(Icons.Default.Close, Msg.presence_act_dismiss, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp))
                }
            }
            if (prog != null) {
                Spacer(Modifier.height(4.dp))
                Box(Modifier.fillMaxWidth().height(3.dp).background(dcs.outlineVariant).testTag("home.away.progress")) {
                    Box(Modifier.fillMaxWidth(prog).fillMaxHeight().background(dcs.primary))
                }
            }
        }
    }
    TelemetryBanner(settings)
    if (showOffers) {
        StarBanner()
        AlertsBanner()
    }
    // the hub's restart (RestartStrip.kt) says itself here in place of the usual look: while it is away, and its crash note as we join
    val online = DataClient.conn == DataClient.Conn.ONLINE
    val restart = DataClient.restartText
    val hasCached = DataClient.listsLoaded || DataClient.sections.isNotEmpty() || DataClient.projects.isNotEmpty() || DataClient.threads.isNotEmpty()
    if (online && restart == null) return
    // Keep viewport steady (0 px layout jump) when cached content is visible: ConnOverlayPill floats over the list instead of shifting it.
    if (!online && restart == null && hasCached) return
    Row(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp).testTag("conn.strip"), verticalAlignment = Alignment.CenterVertically) {
        DDot(if (online) dcs.primary else if (restart != null || DataClient.conn == DataClient.Conn.CONNECTING) dwarn else dcs.error, 8); Spacer(Modifier.width(8.dp))
        DMono(restart?.let { Tr.t(it) } ?: if (DataClient.conn == DataClient.Conn.CONNECTING) Msg.android_conn_connecting(DataClient.hubName) else Msg.android_conn_offline, dcs.onSurface, 12, Modifier.weight(1f))
        if (!online) {
            Spacer(Modifier.width(8.dp))
            DMono(Msg.android_hub, dcs.primary, 12, Modifier.testTag("conn.hub").clickable(onClick = hub).padding(horizontal = 4.dp, vertical = 4.dp), bold = true)
        }
    }
}

@Composable
private fun PairScreen(onDemo: (() -> Unit)? = null) {
    var text by remember(DataClient.pairEpoch) { mutableStateOf("") }
    var address by remember(DataClient.pairEpoch) { mutableStateOf("") }
    var code by remember(DataClient.pairEpoch) { mutableStateOf("") }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    // the in-app scanner (Scanner.kt): over this screen while open; a camera refused or missing leaves a note here, beside the photo and the paste
    val scan = pairScanner()
    val photo = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.GetContent()) { uri ->
        if (uri != null) pairingFromImage(ctx, uri)?.let { DataClient.pair(it) } ?: run { DataClient.pairingError = Msg.native_pair_scanner_invalid }
    }
    if (scan.open) { ScannerView(scan.close, scan.failed) { scan.close(); DataClient.pair(it) }; return }
    // centred when it fits; scrolls when it does not (a phone in landscape, a large font, the keyboard up): the short code and its button stay reachable
    Box(Modifier.fillMaxSize().imePadding(), contentAlignment = Alignment.Center) {
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(24.dp)) {
        DMono("BACKPLANE", dcs.primary, 13, bold = true)
        Spacer(Modifier.height(8.dp))
        Text(streamed(if (DataClient.needsRepair) Msg.android_pair_repair else if (DataClient.adding) Msg.android_hub_add else Msg.native_pair_title), color = dcs.onSurface, fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.height(4.dp))
        Text(streamed(if (DataClient.needsRepair) Msg.android_pair_revoked else Msg.android_pair_paste), color = dcs.onSurfaceVariant, fontSize = 14.sp)
        Spacer(Modifier.height(16.dp))
        EnterpriseCard(inSettings = false, onConnected = {})
        Spacer(Modifier.height(16.dp))
        DLine()
        Spacer(Modifier.height(16.dp))
        // the keyboard's Done presses Pair, Next (address) moves to the code, Go (code) presses Pair with code: each only when its button is on
        val pairGo = { if (text.isNotBlank() && !DataClient.pairingBusy) DataClient.pair(text) }
        val codeGo = {
            if (address.isNotBlank() && code.isNotBlank() && !DataClient.pairingBusy) { val l = Pairing.codeLink(address.trim(), code); if (l == null) DataClient.pairingError = Msg.android_pair_code_bad else DataClient.pair(l) }
        }
        val codeFocus = remember { FocusRequester() }
        DField(text, { text = it }, "http://host:3787/pair#invite=…", Modifier.testTag("pair.field"), single = true, keyboard = KeyboardOptions(imeAction = ImeAction.Done), actions = KeyboardActions(onDone = { pairGo() }), mono = true)
        if (DataClient.pairingError.isNotEmpty()) { Spacer(Modifier.height(8.dp)); Text(streamed(Tr.t(DataClient.pairingError)), color = dcs.onSurfaceVariant, fontSize = 13.sp) }
        Spacer(Modifier.height(16.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DBtn(Msg.native_pair_action, true, text.isNotBlank() && !DataClient.pairingBusy, Modifier.testTag("pair.go")) { pairGo() }
            DBtn(Msg.native_pair_scanner_title, false, !DataClient.pairingBusy, Modifier.testTag("pair.scan"), onClick = scan.start)
            if (DataClient.adding && DataClient.link != null) DBtn(Msg.common_cancel, false, true, Modifier.testTag("pair.cancel")) { DataClient.adding = false; DataClient.pairingError = "" }
        }
        Spacer(Modifier.height(8.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DBtn(Msg.android_pair_photo, false, !DataClient.pairingBusy, Modifier.testTag("pair.photo")) { photo.launch("image/*") }
            if (onDemo != null) DBtn(Msg.native_demo_try, false, !DataClient.pairingBusy, Modifier.testTag("pair.demo"), onClick = onDemo)
        }
        if (scan.note.isNotEmpty()) { Spacer(Modifier.height(8.dp)); ScanNote(scan) }
        // revoked: the other paired hubs are one tap away
        val others = DataClient.links.drop(1).mapNotNull { Pairing.key(it) }
        if (DataClient.needsRepair && others.isNotEmpty()) {
            Spacer(Modifier.height(16.dp)); Text(Msg.android_pair_other, color = dcs.onSurfaceVariant, fontSize = 13.sp); Spacer(Modifier.height(8.dp))
            others.forEach { k -> DBtn(DataClient.hubLabel(k), false, modifier = Modifier.testTag("pair.use.$k")) { DataClient.useHub(k) } }
        }
        Spacer(Modifier.height(24.dp))
        Text(Msg.android_pair_code_lead, color = dcs.onSurfaceVariant, fontSize = 13.sp)
        Spacer(Modifier.height(8.dp))
        DField(address, { address = it }, "host:port", Modifier.testTag("pair.address"), single = true, keyboard = KeyboardOptions(imeAction = ImeAction.Next), actions = KeyboardActions(onNext = { codeFocus.requestFocus() }), mono = true)
        Spacer(Modifier.height(8.dp))
        DField(code, { code = it }, "ABCD-2345", Modifier.testTag("pair.code"), single = true, keyboard = KeyboardOptions(imeAction = ImeAction.Go), actions = KeyboardActions(onGo = { codeGo() }), focus = codeFocus, mono = true)
        Spacer(Modifier.height(16.dp))
        DBtn(Msg.android_pair_code, false, address.isNotBlank() && code.isNotBlank() && !DataClient.pairingBusy, Modifier.testTag("pair.code.go")) { codeGo() }
    }
    }
}

/** A link from outside the app names the hub it would pair with; Cancel comes first. */
@Composable
private fun AskPair(link: String) {
    val hub = Pairing.invitation(link)?.origin ?: Pairing.key(link)
    if (hub == null) { LaunchedEffect(link) { DataClient.askLink = null; DataClient.pairingError = Msg.android_pair_link_bad }; return }
    Column(Modifier.fillMaxSize().background(dcs.background).padding(24.dp), verticalArrangement = Arrangement.Center) {
        Text(Msg.android_pair_ask, color = dcs.onSurface, fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.height(8.dp))
        DMono(hub, dcs.onSurface, 14)
        Spacer(Modifier.height(8.dp))
        Text(Msg.android_pair_ask_note, color = dcs.onSurfaceVariant, fontSize = 14.sp)
        Spacer(Modifier.height(16.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DBtn(Msg.common_cancel, true, true, Modifier.testTag("pair.ask.cancel")) { DataClient.askLink = null }
            DBtn(Msg.native_pair_action, false, true, Modifier.testTag("pair.ask.yes")) { DataClient.askLink = null; DataClient.pair(link) }
        }
    }
}

@Composable
internal fun DField(v: String, on: (String) -> Unit, hint: String, modifier: Modifier = Modifier, lines: Int = 1, line: Color = Color.Unspecified, single: Boolean = false, keyboard: KeyboardOptions = KeyboardOptions.Default, actions: KeyboardActions = KeyboardActions.Default, focus: FocusRequester? = null, mono: Boolean = false, atEnd: Boolean = false) {
    val face = if (mono) BpMono else BpUi; val size = if (mono) 13.sp else 15.sp
    var focused by remember { mutableStateOf(false) }
    Box(modifier.fillMaxWidth().clip(dShape).background(dview).border(dFieldLine(line, focused), dShape).padding(horizontal = 10.dp, vertical = 10.dp)) {
        if (v.isEmpty()) Text(streamed(hint), color = dfaint, fontFamily = face, fontSize = size, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (atEnd) { // opened on words that are there already: the cursor stands behind them
            var held by remember { mutableStateOf(androidx.compose.ui.text.input.TextFieldValue(v, androidx.compose.ui.text.TextRange(v.length))) }
            BasicTextField(if (held.text == v) held else held.copy(text = v), { held = it; if (it.text != v) on(it.text) }, textStyle = TextStyle(color = dcs.onSurface, fontFamily = face, fontSize = size), cursorBrush = SolidColor(dcs.primary), singleLine = single, maxLines = if (single) 1 else lines, keyboardOptions = keyboard, keyboardActions = actions, modifier = Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }.let { m -> focus?.let { m.focusRequester(it) } ?: m })
        } else BasicTextField(v, on, textStyle = TextStyle(color = dcs.onSurface, fontFamily = face, fontSize = size), cursorBrush = SolidColor(dcs.primary), singleLine = single, maxLines = if (single) 1 else lines, keyboardOptions = keyboard, keyboardActions = actions, modifier = Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }.let { m -> focus?.let { m.focusRequester(it) } ?: m })
    }
}

/** A field's border: a caller's own colour (an error) wins; else the accent at 1.5 dp while focused, as the composer's box, and the quiet line otherwise. */
@Composable
internal fun dFieldLine(line: Color, focused: Boolean): BorderStroke =
    if (line != Color.Unspecified) BorderStroke(1.dp, line) else if (focused) BorderStroke(1.5.dp, dcs.primary) else BorderStroke(1.dp, dcs.outlineVariant)

@Composable
internal fun DBtn(label: String, primary: Boolean, enabled: Boolean = true, modifier: Modifier = Modifier, danger: Boolean = false, small: Boolean = false, lines: Int = 1, busy: Boolean = false, onClick: () -> Unit) {
    val bg = if (primary && enabled) dcs.primary else dcs.surfaceContainerHigh
    val fg = if (primary && enabled) dcs.onPrimary else if (!enabled) dfaint else if (danger) dcs.error else dcs.onSurface
    Box(modifier.clip(dShape).background(bg).border(BorderStroke(1.dp, if (primary && enabled) dcs.primary else dcs.outlineVariant), dShape).clickable(enabled = enabled && !busy, onClick = onClick).heightIn(min = if (small) 30.dp else 44.dp).padding(horizontal = if (small) 8.dp else 14.dp, vertical = if (lines > 1) 6.dp else 0.dp), contentAlignment = Alignment.Center) {
        if (busy) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                CircularProgressIndicator(Modifier.size(if (small) 11.dp else 13.dp), strokeWidth = 1.5.dp, color = fg)
                Text(streamed(label), color = fg, fontFamily = BpUi, fontSize = if (small) 12.sp else 14.sp, fontWeight = FontWeight.SemiBold, maxLines = lines)
            }
        } else {
            Text(streamed(label), color = fg, fontFamily = BpUi, fontSize = if (small) 12.sp else 14.sp, fontWeight = FontWeight.SemiBold, maxLines = lines)
        }
    }
}

/** The composer's picture tools, the same in a thread and on New thread: Attach (Choose a photo, Take a photo, and what `more` adds) and Draw;
 *  each picture made ready (DataClient.prepared) goes into `pending`; `say` gets the line for the composer's notice ("" clears it). */
/** Retained state, coroutine scope and activity-result launchers for PhotoTools so hiding the buttons (e.g. under compact landscape IME) never cancels in-flight image/video preparation. */
internal class PhotoToolsState(
    val tag: String,
    val say: (String) -> Unit,
    val onPaste: () -> Unit,
    val onPick: () -> Unit,
    val onCamera: () -> Unit,
    val onDraw: () -> Unit,
)

@Composable
internal fun rememberPhotoTools(
    pending: androidx.compose.runtime.snapshots.SnapshotStateList<ByteArray>,
    say: (String) -> Unit,
    tag: String,
    onVideos: ((List<android.net.Uri>) -> Unit)? = null,
    trackJob: ((kotlinx.coroutines.Job) -> Unit)? = null,
): PhotoToolsState {
    val ctx = androidx.compose.ui.platform.LocalContext.current; val scope = rememberCoroutineScope()
    val pick = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.PickMultipleVisualMedia(4)) { uris ->
        if (uris.isNotEmpty()) {
            val job = scope.launch {
                val vids = mutableListOf<android.net.Uri>()
                for (uri in uris) {
                    if (VideoMedia.isVideoUri(ctx, uri)) {
                        vids.add(uri)
                    } else {
                        val b = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { DataClient.prepared(ctx, uri) }
                        if (b != null) { if (pending.size < 4) pending.add(b) } else say(Msg.android_picture_bad)
                    }
                }
                if (vids.isNotEmpty()) onVideos?.invoke(vids)
            }
            trackJob?.invoke(job)
        }
    }
    // the camera's photo (Take a photo, by Attach): into the app's cache through its FileProvider, then made ready like a chosen one
    var shotUri by remember { mutableStateOf<android.net.Uri?>(null) }
    val shoot = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.TakePicture()) { ok ->
        val u = shotUri
        if (ok && u != null) {
            val job = scope.launch { val b = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { DataClient.prepared(ctx, u) }; if (b != null) pending.add(b) else say(Msg.android_photo_bad) }
            trackJob?.invoke(job)
        }
    }
    fun takePhoto() = runCatching {
        val dir = java.io.File(ctx.cacheDir, "camera").apply { mkdirs() }
        dir.listFiles()?.filter { System.currentTimeMillis() - it.lastModified() > 3_600_000 }?.forEach { it.delete() }
        val u = androidx.core.content.FileProvider.getUriForFile(ctx, ctx.packageName + ".files", java.io.File(dir, "photo-${System.currentTimeMillis()}.jpg"))
        shotUri = u; shoot.launch(u)
    }.onFailure { say(Msg.android_camera_failed) }
    val camAsk = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) { say(""); takePhoto() } else say(Msg.android_camera_off)
    }
    var drawing by remember { mutableStateOf(false) }
    if (drawing) DrawPadSheet({ drawing = false }) { pending.add(it); say("") }
    return PhotoToolsState(
        tag = tag,
        say = say,
        onPaste = {
            val clipboard = ctx.getSystemService(android.content.ClipboardManager::class.java)
            val clip = clipboard?.primaryClip
            val uris = (0 until (clip?.itemCount ?: 0)).mapNotNull { clip?.getItemAt(it)?.uri }.filter { it.scheme == "content" }
            if (uris.isEmpty()) say(Msg.android_picture_bad)
            val job = scope.launch {
                for (uri in uris.take((4 - pending.size).coerceAtLeast(0))) {
                    val b = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { runCatching { DataClient.prepared(ctx, uri) }.getOrNull() }
                    if (b != null && pending.size < 4) pending.add(b) else say(Msg.android_picture_bad)
                }
            }
            trackJob?.invoke(job)
        },
        onPick = {
            pick.launch(androidx.activity.result.PickVisualMediaRequest(if (onVideos == null) androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia.ImageOnly else androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia.ImageAndVideo))
        },
        onCamera = {
            if (androidx.core.content.ContextCompat.checkSelfPermission(ctx, android.Manifest.permission.CAMERA) == android.content.pm.PackageManager.PERMISSION_GRANTED) takePhoto() else camAsk.launch(android.Manifest.permission.CAMERA)
        },
        onDraw = { drawing = true },
    )
}

@Composable
internal fun PhotoToolsButtons(
    state: PhotoToolsState,
    more: @Composable (close: () -> Unit) -> Unit = {},
) {
    var attachMenu by remember { mutableStateOf(false) }
    Box(Modifier.size(40.dp).clip(dShape).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).clickable { if (DataClient.canSendImages) attachMenu = true else state.say(Msg.android_pictures_old) }.testTag("${state.tag}.attach"), contentAlignment = Alignment.Center) {
        Icon(Icons.Default.AttachFile, Msg.composer_attach, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp))
        DropdownMenu(attachMenu, { attachMenu = false }) {
            DropdownMenuItem({ Text(Msg.native_attach_paste) }, { attachMenu = false; state.onPaste() }, Modifier.testTag("${state.tag}.attach.paste"))
            DropdownMenuItem({ Text(Msg.android_photo_choose, fontFamily = BpUi) }, { attachMenu = false; state.onPick() }, Modifier.testTag("${state.tag}.attach.pick"), leadingIcon = { Icon(Icons.Default.Image, null) })
            DropdownMenuItem({ Text(Msg.android_photo_take, fontFamily = BpUi) }, { attachMenu = false; state.onCamera() }, Modifier.testTag("${state.tag}.attach.camera"), leadingIcon = { Icon(Icons.Default.PhotoCamera, null) })
            more { attachMenu = false }
        }
    }
    Box(Modifier.size(40.dp).clip(dShape).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).clickable { if (DataClient.canSendImages) state.onDraw() else state.say(Msg.android_pictures_old) }.testTag("${state.tag}.draw"), contentAlignment = Alignment.Center) { Icon(Icons.Default.Draw, Msg.draw_title, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp)) }
}

@Composable
internal fun PhotoTools(
    pending: androidx.compose.runtime.snapshots.SnapshotStateList<ByteArray>,
    say: (String) -> Unit,
    tag: String,
    onVideos: ((List<android.net.Uri>) -> Unit)? = null,
    trackJob: ((kotlinx.coroutines.Job) -> Unit)? = null,
    more: @Composable (close: () -> Unit) -> Unit = {},
) {
    val state = rememberPhotoTools(pending, say, tag, onVideos, trackJob)
    PhotoToolsButtons(state, more)
}

/** The pictures waiting to go with a message: tap for a full preview, × to remove. */
@Composable
internal fun PendingPics(pending: androidx.compose.runtime.snapshots.SnapshotStateList<ByteArray>, tag: String) {
    if (pending.isEmpty()) return
    var selected by remember(pending) { mutableStateOf<Int?>(null) }
    val white = androidx.compose.ui.graphics.Color.White
    val shade = androidx.compose.ui.graphics.Color.Black.copy(alpha = .72f)
    selected?.let { i ->
        val image = pending.getOrNull(i) ?: return@let
        ZoomPicDialog({ selected = null }) { m, close ->
            Column(m) {
                val dims = remember(image) {
                    val o = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
                    android.graphics.BitmapFactory.decodeByteArray(image, 0, image.size, o)
                    "${o.outWidth}×${o.outHeight} · ${(image.size + 1023) / 1024} KB"
                }
                Row(Modifier.fillMaxWidth().height(56.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (pending.size > 1) {
                        Text("‹", Modifier.clickable { selected = (i + pending.size - 1) % pending.size }.padding(14.dp), color = white, fontSize = 22.sp)
                        Text("${i+1} / ${pending.size}", color = white, fontSize = 12.sp)
                        Text("›", Modifier.clickable { selected = (i + 1) % pending.size }.padding(14.dp), color = white, fontSize = 22.sp)
                    }
                    Text(dims, Modifier.weight(1f).padding(horizontal = 8.dp), color = white, fontSize = 13.sp)
                    IconButton(onClick = close) { Icon(Icons.Default.Close, Msg.common_close, tint = white) }
                }
                ZoomPic(image, Modifier.fillMaxWidth().weight(1f), close)
            }
        }
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val cap = if (pending.size == 3) ((maxWidth - 17.dp) / 3).coerceIn(96.dp, 158.dp) else 158.dp
        val scroll = rememberScrollState()
        Row(Modifier.fillMaxWidth().horizontalScroll(scroll), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            pending.toList().forEachIndexed { index, b ->
                Box(Modifier.testTag("$tag.pending").clickable { selected = index }) {
                    val width = remember(b) {
                        val o = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
                        android.graphics.BitmapFactory.decodeByteArray(b, 0, b.size, o)
                        (76f * o.outWidth / o.outHeight.coerceAtLeast(1)).coerceIn(96f, 158f).dp
                    }
                    AnimatedPic(b, Modifier.size(width.coerceAtMost(cap), 76.dp).clip(dShape), contentScale = androidx.compose.ui.layout.ContentScale.Crop, maxSidePx = PictureDecode.PREVIEW)
                    Box(Modifier.padding(5.dp).size(19.dp).background(dcs.primary, androidx.compose.foundation.shape.CircleShape), contentAlignment = Alignment.Center) {
                        Text((index + 1).toString(), color = dcs.onPrimary, fontSize = 11.sp)
                    }
                    Box(Modifier.align(Alignment.TopEnd).padding(3.dp).size(28.dp).background(shade, androidx.compose.foundation.shape.CircleShape).clickable { pending.remove(b) }.testTag("$tag.pending.remove"), contentAlignment = Alignment.Center) {
                        Icon(Icons.Default.Close, Msg.ios_picture_remove, tint = white, modifier = Modifier.size(14.dp))
                    }
                }
            }
        }
        if (scroll.canScrollForward) Box(Modifier.align(Alignment.CenterEnd).size(18.dp, 76.dp)
            .background(androidx.compose.ui.graphics.Brush.horizontalGradient(listOf(dcs.surface.copy(alpha = 0f), dcs.surface))))
    }
}

/** A file sent with a message, or waiting in the composer (with its × to drop it): a document mark and its name. */
@Composable
internal fun FileChip(name: String, modifier: Modifier = Modifier, remove: (() -> Unit)? = null) {
    Row(modifier.clip(dShape).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).padding(start = 8.dp, end = if (remove == null) 10.dp else 2.dp).heightIn(min = 36.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Default.Description, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp))
        DMono(name, dcs.onSurface, 12, Modifier.widthIn(max = 220.dp))
        if (remove != null) Box(Modifier.size(32.dp).clickable(onClick = remove).testTag("thread.pending.file.remove"), contentAlignment = Alignment.Center) { Icon(Icons.Default.Close, Msg.common_remove, tint = dcs.onSurfaceVariant, modifier = Modifier.size(14.dp)) }
    }
}

/** The composer's model chip: the hub's "claude / opus / high" in a line box; a tap opens the picker, held it shows the [favorites] under the same finger. */
@Composable
internal fun ModelChip(text: String, tag: String, modifier: Modifier = Modifier, provider: String = "", resetAt: Long = 0, favorites: FavoriteMenuState? = null, onClick: () -> Unit) {
    val pv = remember(provider, text) { provider.ifEmpty { ProviderMarks.providerOfChip(text) } }
    Box(modifier.height(40.dp).clip(dShape).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).then(if (favorites != null) Modifier.favoritePress(favorites) else Modifier).clickable(onClick = onClick).padding(horizontal = 10.dp).testTag(tag), contentAlignment = Alignment.CenterStart) {
        favorites?.let { FavoriteMenu(it) }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (pv.isNotEmpty()) ProviderMark(pv, 14.dp)
            val parts = text.split(" / ", limit = 3)
            val reset = if (resetAt > 0) key(resetAt) {
                val now by produceState(System.currentTimeMillis() / 1000) {
                    while (value < resetAt) {
                        kotlinx.coroutines.delay(((resetAt - value - 1) % 60 + 1) * 1000)
                        value = System.currentTimeMillis() / 1000
                    }
                }
                chipResetTime(resetAt, now)
            } else null
            if (reset != null) {
                Column(Modifier.weight(1f)) {
                    Text(streamed(text.substringBeforeLast(" · ")), color = dcs.onSurface, fontFamily = BpMono, fontSize = 11.sp,
                        lineHeight = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(streamed("${text.substringAfterLast(" · ")} · $reset"), color = dcs.onSurface, fontFamily = BpMono,
                        fontSize = 11.sp, lineHeight = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            } else if (parts.size == 3 && pv.isNotEmpty()) {
                val model = if (parts[1] == "default") Msg.common_default else parts[1]
                val effort = if (parts[2] == "auto") Msg.model_level_auto else Tr.t(parts[2])
                Text(
                    streamed("$model\n$effort"),
                    color = dcs.onSurface,
                    fontFamily = BpMono,
                    fontSize = 11.sp,
                    lineHeight = 13.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            } else DMono(Tr.t(text), dcs.onSurface, 12)
        }
    }
}

private enum class HomeTab { INBOX, CREW, BENCH }

// ---- home: mobile-native Inbox | Crew | Bench tabs (with persistent top-bar Bub + global Search)
/** The project page open over the home list, with the hub it belongs to (DataClient.usingKey): it outlives HomeScreen while a thread opened from it
 *  is in front, so Back lands on the page again; a page of another hub is not shown. The row only gives the page its key and title. */
private var homeSecPage by mutableStateOf<Pair<String, DSecRow>?>(null)
/** The home tab on show, kept the same way: Back from a thread or a project page lands on the tab it was opened from. */
private val homeTab = mutableStateOf(HomeTab.INBOX)

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun HomeScreen(open: (String) -> Unit, settings: () -> Unit, hub: () -> Unit, addProject: () -> Unit, newThread: (String) -> Unit, openSwarm: (String) -> Unit, openViewer: (String, String) -> Unit = { _, _ -> }, onFocus: () -> Unit = {}, openRoom: (DataClient.Room) -> Unit) {
    var q by remember { mutableStateOf("") }
    var searchOpen by remember { mutableStateOf(false) }
    var crewOpen by remember { mutableStateOf(false) }
    var tab by homeTab
    ShareOrigin { tab to homeSecPage }
    var projMenu by remember { mutableStateOf<DProject?>(null) }
    var botDelete by remember { mutableStateOf<DataClient.Bot?>(null) }
    var roomDelete by remember { mutableStateOf<DataClient.Room?>(null) }
    // the project the long press was on stays after its sheet closes: Rename, Badge and Remove open their own box after it (the sheet alone closes)
    var projSheet by remember { mutableStateOf(false) }
    var pickNew by remember { mutableStateOf<DProject?>(null) }
    var newSwarm by remember { mutableStateOf<DProject?>(null) }   // New swarm's sheet, from a project's menu   // a project on more than one machine: where the new thread starts
    // a project's page (sections), over the list until Back; kept outside the screen (homeSecPage) so Back from a thread it opened comes back to it,
    // and from a New thread or swarm started on it (left open under them, so Back from those lands on it, then the Bench)
    val secPage = homeSecPage?.takeIf { it.first == DataClient.usingKey }?.second
    fun showSec(r: DSecRow?) { homeSecPage = r?.let { DataClient.usingKey to it } }
    var secMenu by remember { mutableStateOf<DSecRow?>(null) }
    var secRename by remember { mutableStateOf<DSection?>(null) }
    var secNewSwarm by remember { mutableStateOf<String?>(null) }   // New swarm from a section project's menu (a project id)
    secPage?.let { p -> androidx.activity.compose.BackHandler { showSec(null) }; ProjectPageScreen(p, open, newThread, openSwarm, openViewer, openRoom) { showSec(null) }; return }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val prefs = remember { ctx.getSharedPreferences("data.ui", android.content.Context.MODE_PRIVATE) }
    var shut by remember { mutableStateOf(prefs.getStringSet("projects.shut", emptySet())!!.toSet()) }
    var workAll by remember { mutableStateOf(emptySet<String>()) } // the bots whose "n more" was pressed
    var treeOpen by remember { mutableStateOf(prefs.getStringSet("tree.open", emptySet())!!.toSet()) } // parents whose subthreads show
    val termsOpen = LocalTermsOpen.current
    val listState = androidx.compose.foundation.lazy.rememberLazyListState()
    var flash by remember { mutableStateOf("") }
    val rowOf = remember { mutableMapOf<String, Int>() }   // a project's header row in the list
    val sectioned = DataClient.has("sections") && DataClient.sections.isNotEmpty()
    val asks = FocusAsks(DataClient.secondMachinePrompt, DataClient.memConflicts)
    val partition = remember(DataClient.sections, asks.count) { partitionSections(DataClient.sections, asks.count) }
    val uberBot = DataClient.bots.firstOrNull { it.uber && it.thread.isNotEmpty() }
    val needsRowIds = remember(DataClient.sections) { DataClient.sections.firstOrNull { it.id == "needs" }?.rows?.map { it.id }?.toSet() ?: emptySet() }
    fun botNeeds(b: DataClient.Bot): Boolean {
        val th = DataClient.threads.firstOrNull { it.id == b.thread }
        return botNeedsAttention(b.thread, th?.state, th?.waiting ?: 0, th?.status ?: "", needsRowIds)
    }
    fun botStatus(b: DataClient.Bot): BotStatusLine {
        val th = DataClient.threads.firstOrNull { it.id == b.thread }
        return botStatusLine(b.note, b.thread, th?.state, th?.waiting ?: 0, th?.status ?: "", needsRowIds, b.uber)
    }
    @Composable fun botToneColor(tone: String) = when (tone) {
        "bad" -> dcs.error
        "run" -> dcs.primary
        else -> dcs.onSurfaceVariant
    }
    // a project link: switch to Bench (or open its group on older hubs)
    LaunchedEffect(DataClient.focusProject, DataClient.projects.size) {
        val id = DataClient.focusProject; if (id.isEmpty() || DataClient.projects.none { it.id == id }) return@LaunchedEffect
        if (sectioned) { tab = HomeTab.BENCH }
        shut = shut - id; prefs.edit().putStringSet("projects.shut", shut).apply(); flash = id; DataClient.focusProject = ""
        kotlinx.coroutines.delay(150)
        rowOf[id]?.let { listState.animateScrollToItem(it) }
        kotlinx.coroutines.delay(2500); if (flash == id) flash = ""
    }
    if (DataClient.listsLoaded || DataClient.sections.isNotEmpty() || DataClient.projects.isNotEmpty() || DataClient.threads.isNotEmpty()) {
        SideEffect {
            DataClient.markFirstCachedPaint("home", DataClient.sections.size + DataClient.threads.size + DataClient.projects.size)
        }
    }
    Column(Modifier.fillMaxSize().background(dcs.surfaceVariant)) {
        // the title is the one machine and hub switcher: it says what the lists show, and its menu changes that, moves to another hub or adds one
        DBar(DataClient.chips.firstOrNull { it.on }?.displayLabel ?: DataClient.hubName.ifEmpty { "Backplane" }, null, { dismiss ->
            MachineItems(dismiss)
            if (DataClient.links.size > 1) MenuHead(Msg.machines_switch_hub)
            DataClient.links.drop(1).mapNotNull { Pairing.key(it) }.forEach { k -> DropdownMenuItem({ Text(streamed(DataClient.hubLabel(k)), fontFamily = BpMono) }, { dismiss(); DataClient.useHub(k) }, Modifier.testTag("home.hub.use.$k")) }
            DropdownMenuItem({ Text(Msg.machines_switch_add, fontFamily = BpUi) }, { dismiss(); DataClient.pairingError = ""; DataClient.adding = true }, Modifier.testTag("home.hub.add"))
            if (termsOn()) DropdownMenuItem({ Text(Msg.android_terminals, fontFamily = BpUi) }, { dismiss(); termsOpen(null) }, Modifier.testTag("home.hub.terms"))
        }) {
            // the crew in the top bar, from every tab (matches the desktop's and the web's pill): Bub one press away, and the switcher beside it
            val crewBots = DataClient.bots.filter { it.thread.isNotEmpty() }.let { all -> all.filter { it.uber } + all.filter { !it.uber } }
            if (sectioned && crewBots.isNotEmpty()) {
                if (uberBot != null) {
                    IconButton(onClick = { open(uberBot.thread) }, modifier = Modifier.testTag("home.bub.quick")) {
                        if (DataClient.has("cats")) BouncingBotCat(uberBot.look, uberBot.color, 26.dp, botNeeds(uberBot))
                        else DMono("@", dcs.primary, 15, bold = true)
                    }
                }
                val crewOthers = crewBots.filter { !it.uber }
                val crewMood = { b: DataClient.Bot -> if (botNeeds(b)) "wait" else if (botStatus(b).tone == "run") "work" else "idle" }
                val plan = crewTopPlan(crewOthers.map(crewMood), 1)
                Box {
                    Row(
                        Modifier.clickable { crewOpen = true }.padding(horizontal = 4.dp, vertical = 10.dp).testTag("home.crew.switch"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        plan.faces.forEach { i -> if (DataClient.has("cats")) BouncingBotCat(crewOthers[i].look, crewOthers[i].color, 20.dp, botNeeds(crewOthers[i])) }
                        if (plan.more > 0) DMono("+${plan.more}", if (plan.hiddenAsks) dcs.error else dcs.onSurfaceVariant, 11)
                        Icon(Icons.Default.KeyboardArrowDown, Msg.sidebar_crew_dock_expand, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp))
                    }
                    // the switcher: every bot on a line of its own with its cat (hopping while it needs the person), its name and its status
                    DropdownMenu(crewOpen, { crewOpen = false }, Modifier.widthIn(min = 260.dp).testTag("home.crew.menu")) {
                        Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp).height(32.dp), verticalAlignment = Alignment.CenterVertically) {
                            DMono("${Msg.sidebar_tab_crew.uppercase()} ${crewBots.size}", dcs.onSurfaceVariant, 11, Modifier.weight(1f), bold = true)
                            DMono("+ ${Msg.bots_new}", dcs.onSurfaceVariant, 11, Modifier.clickable { crewOpen = false; newThread(DataClient.CHATS) }.padding(horizontal = 6.dp, vertical = 4.dp).testTag("home.crew.new"))
                            DMono("${Msg.sidebar_tab_crew} ›", dcs.onSurfaceVariant, 11, Modifier.clickable { crewOpen = false; tab = HomeTab.CREW; searchOpen = false; q = "" }.padding(horizontal = 6.dp, vertical = 4.dp).testTag("home.crew.tab"))
                        }
                        DLine()
                        crewBots.forEach { b ->
                            val st = botStatus(b)
                            DropdownMenuItem(
                                { DMono(b.name, dcs.onSurface, 13, bold = b.uber) },
                                { crewOpen = false; open(b.thread) },
                                Modifier.testTag("home.crew.bot.${b.id}"),
                                leadingIcon = { if (DataClient.has("cats")) BouncingBotCat(b.look, b.color, if (b.uber) 26.dp else 22.dp, botNeeds(b)) else DMono("@", dcs.primary, 13, bold = true) },
                                trailingIcon = { DMono(statusLabel(st.word), botToneColor(st.tone), 11) },
                            )
                        }
                    }
                }
            }
            if (sectioned && DataClient.has("search")) {
                IconButton(onClick = { searchOpen = !searchOpen; if (!searchOpen) q = "" }, modifier = Modifier.testTag("home.search.toggle")) {
                    Icon(if (searchOpen) Icons.Default.Close else Icons.Default.Search, if (searchOpen) Msg.common_close else Msg.common_search, tint = if (searchOpen) dcs.primary else dcs.onSurfaceVariant)
                }
            }
            // the one create control, from every tab
            Box {
                var creating by remember { mutableStateOf(false) }
                IconButton(onClick = { creating = true }, modifier = Modifier.testTag("home.new")) { Icon(Icons.Default.Add, Msg.project_create_group, tint = dcs.primary) }
                DropdownMenu(creating, { creating = false }, Modifier.testTag("home.new.menu")) {
                    DataClient.projects.firstOrNull { it.id != DataClient.CHATS }?.let { p -> DropdownMenuItem({ Text(Msg.thread_new, fontFamily = BpUi) }, { creating = false; newThread(p.id) }, Modifier.testTag("home.new.thread")) }
                    DropdownMenuItem({ Text(Msg.project_create_menu, fontFamily = BpUi) }, { creating = false; addProject() }, Modifier.testTag("home.new.project"))
                    DropdownMenuItem({ Text(Msg.chats_new_noproject, fontFamily = BpUi) }, { creating = false; newThread(DataClient.CHATS) }, Modifier.testTag("home.new.chat"))
                }
            }
            FocusToolbarButton(onOpen = onFocus)
            IconButton(onClick = settings, modifier = Modifier.testTag("home.settings")) { Icon(Icons.Default.Settings, Msg.palette_settings, tint = dcs.onSurfaceVariant) }
        }
        var execFocusEnabled by remember { mutableStateOf(false) }
        var execFocusPending by remember { mutableStateOf(0) }
        LaunchedEffect(DataClient.conn) {
            runCatching {
                val reply = DataClient.call("focus.get")
                val obj = reply.optJSONObject("result") ?: reply
                execFocusEnabled = obj.optBoolean("enabled", false)
                execFocusPending = obj.optInt("pendingCount", 0)
            }
        }
        ConnBanner(hub, settings)
        NoProviderBanner { DataClient.openAccounts = true }
        if (sectioned) {
            val searchFocus = remember { androidx.compose.ui.focus.FocusRequester() }
            LaunchedEffect(searchOpen) { if (searchOpen) runCatching { searchFocus.requestFocus() } }
            if (searchOpen && DataClient.has("search")) {
                Row(Modifier.fillMaxWidth().padding(start = 10.dp, end = 4.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.weight(1f)) { DField(q, { q = it }, Msg.android_search_hint, Modifier.focusRequester(searchFocus).testTag("home.searchfield")) }
                    IconButton(onClick = { q = ""; searchOpen = false }, modifier = Modifier.testTag("home.search.close")) { Icon(Icons.Default.Close, Msg.common_close, tint = dcs.onSurfaceVariant) }
                }
                DLine()
                if (q.isNotBlank()) {
                    Box(Modifier.weight(1f)) { SearchResults(q, open) }
                }
            }
            if (!searchOpen || q.isBlank()) {
                val sideTabOf = { id: String -> DataClient.sideTabs.firstOrNull { it.id == id } }
                val focusTitle = sideTabOf("focus")?.title?.takeIf { it.isNotEmpty() }?.let { Tr.t(it) } ?: Msg.mobile_tab_focus
                val projectsTitle = sideTabOf("projects")?.title?.takeIf { it.isNotEmpty() }?.let { Tr.t(it) } ?: Msg.mobile_tab_projects
                val crewTitle = sideTabOf("crew")?.title?.takeIf { it.isNotEmpty() }?.let { Tr.t(it) } ?: Msg.mobile_tab_crew
                val focusBadge = partition.focusBadge(sideTabOf("focus")?.takeIf { it.tone == "bad" }?.count)
                val localCrewAsks = DataClient.bots.count { b -> b.thread.isNotEmpty() && (DataClient.threads.firstOrNull { it.id == b.thread }?.waiting ?: 0) > 0 }
                val crewBadge = maxOf(sideTabOf("crew")?.count ?: 0, localCrewAsks)
                val validTabs = listOf("crew", "focus", "projects")
                val orderedTabs = buildList {
                    DataClient.sideTabs.map { it.id }.filter { it in validTabs }.forEach { if (it !in this) add(it) }
                    validTabs.forEach { if (it !in this) add(it) }
                }
                val paneOpenLocal = remember { mutableStateMapOf<String, Boolean>() }
                LaunchedEffect(DataClient.sideTabs) { paneOpenLocal.clear() }
                fun isPaneOpen(id: String): Boolean = paneOpenLocal[id] ?: sideTabOf(id)?.open ?: true
                fun togglePane(id: String) {
                    paneOpenLocal[id] = !isPaneOpen(id)
                    DataClient.rowAct("pane-fold", id)
                }
                val bots = DataClient.bots.filter { !it.uber && it.thread.isNotEmpty() }
                val rooms = DataClient.Room.crew(DataClient.rooms)
                val hist = DataClient.history

                Box(Modifier.weight(1f).fillMaxWidth()) {
                    LazyColumn(Modifier.fillMaxSize().testTag("home.list"), state = listState) {
                        for ((idx, tabId) in orderedTabs.withIndex()) {
                            val openNow = isPaneOpen(tabId)
                            val title = when (tabId) {
                                "crew" -> crewTitle
                                "projects" -> projectsTitle
                                else -> focusTitle
                            }
                            val count = when (tabId) {
                                "crew" -> crewBadge
                                "focus" -> focusBadge
                                else -> sideTabOf("projects")?.count ?: 0
                            }
                            val tone = when (tabId) {
                                "crew" -> if (crewBadge > 0) (sideTabOf("crew")?.tone?.ifEmpty { "bad" } ?: "bad") else ""
                                "focus" -> if (focusBadge > 0) (if (asks.count > 0) "bad" else sideTabOf("focus")?.tone?.ifEmpty { "bad" } ?: "bad") else ""
                                else -> sideTabOf("projects")?.tone ?: ""
                            }
                            item("pane.head.$tabId") {
                                val dragMod = Modifier.pointerInput(orderedTabs, tabId) {
                                    var dy = 0f
                                    detectDragGesturesAfterLongPress(
                                        onDragStart = { dy = 0f },
                                        onDragCancel = { dy = 0f },
                                        onDragEnd = {
                                            val target = when {
                                                dy > 40f && idx + 1 < orderedTabs.size -> idx + 1
                                                dy < -40f && idx > 0 -> idx - 1
                                                else -> -1
                                            }
                                            dy = 0f
                                            if (target >= 0) {
                                                val next = orderedTabs.toMutableList()
                                                val moved = next.removeAt(idx)
                                                next.add(target, moved)
                                                DataClient.sidebarAct("tabs-order", next.joinToString(","))
                                            }
                                        },
                                        onDrag = { _, dragAmount -> dy += dragAmount.y },
                                    )
                                }
                                Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant)) {
                                    DLine()
                                    Row(
                                        dragMod
                                            .fillMaxWidth()
                                            .heightIn(min = 40.dp)
                                            .clickable { togglePane(tabId) }
                                            .padding(horizontal = 14.dp, vertical = 6.dp)
                                            .testTag("home.pane.$tabId"),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        Icon(
                                            if (openNow) Icons.Default.ExpandMore else Icons.Default.ChevronRight,
                                            null,
                                            tint = dcs.onSurfaceVariant,
                                            modifier = Modifier.size(16.dp),
                                        )
                                        DMono(streamed(title).uppercase(), dcs.onSurface, 12, bold = true)
                                        if (count > 0) {
                                            val badgeColor = when (tone) {
                                                "bad" -> dcs.error
                                                "run" -> dcs.primary
                                                "wait" -> dwarn
                                                "ok" -> dok
                                                else -> dcs.onSurfaceVariant
                                            }
                                            DMono("$count", badgeColor, 11, bold = tone == "bad")
                                        }
                                        Spacer(Modifier.weight(1f))
                                    }
                                    DLine()
                                }
                            }
                            if (!openNow) continue
                            when (tabId) {
                                "crew" -> {
                                    uberBot?.let { b ->
                                        item("crew.bub") {
                                            Row(
                                                Modifier
                                                    .fillMaxWidth()
                                                    .heightIn(min = 50.dp)
                                                    .clickable { open(b.thread) }
                                                    .padding(horizontal = 14.dp, vertical = 8.dp)
                                                    .testTag("crew.bub"),
                                                verticalAlignment = Alignment.CenterVertically,
                                            ) {
                                                if (DataClient.has("cats")) BouncingBotCat(b.look, b.color, 36.dp, botNeeds(b))
                                                else DMono("@", dcs.primary, 15, bold = true)
                                                Spacer(Modifier.width(10.dp))
                                                // the name keeps its width; a long note (a move that failed) takes what is left and is cut with an ellipsis, never the name
                                                Text(streamed(b.name), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
                                                Spacer(Modifier.width(10.dp))
                                                BotSays(b, Modifier.weight(1f))
                                                BotFold(b.work)
                                            }
                                        }
                                    }
                                    uberBot?.let { b -> botWork(b, workAll, { workAll = it }, open) }
                                    if (bots.isNotEmpty()) {
                                        item("crew.bots.head") { DMono(Msg.plane_heading_bots.uppercase(), dcs.onSurfaceVariant, 11, Modifier.fillMaxWidth().padding(start = 14.dp, top = 10.dp, bottom = 4.dp), bold = true) }
                                        for (b in bots) { item(key = "cb:${b.id}") {
                                            Row(
                                                Modifier
                                                    .fillMaxWidth()
                                                    .heightIn(min = 46.dp)
                                                    .combinedClickable(onClick = { open(b.thread) }, onLongClick = if (b.delete) ({ botDelete = b }) else null)
                                                    .padding(horizontal = 14.dp, vertical = 6.dp)
                                                    .testTag("side.@${b.name}"),
                                                verticalAlignment = Alignment.CenterVertically,
                                            ) {
                                                if (DataClient.has("cats")) BouncingBotCat(b.look, b.color, 26.dp, botNeeds(b))
                                                else DMono("@", dcs.primary, 14, bold = true)
                                                Spacer(Modifier.width(10.dp))
                                                Text(streamed(b.name), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium, maxLines = 1, modifier = Modifier.weight(1f))
                                                BotSays(b)
                                                BotFold(b.work)
                                            }
                                        }; botWork(b, workAll, { workAll = it }, open) }
                                    }
                                    if (rooms.isNotEmpty()) {
                                        item("crew.rooms.head") { DMono(Msg.plane_heading_rooms.uppercase(), dcs.onSurfaceVariant, 11, Modifier.fillMaxWidth().padding(start = 14.dp, top = 12.dp, bottom = 4.dp), bold = true) }
                                        items(rooms, key = { "cr:${it.id}" }) { r ->
                                            Row(
                                                Modifier
                                                    .fillMaxWidth()
                                                    .heightIn(min = 46.dp)
                                                    .combinedClickable(onClick = { openRoom(r) }, onLongClick = if (r.delete) ({ roomDelete = r }) else null)
                                                    .padding(horizontal = 14.dp, vertical = 6.dp)
                                                    .testTag("side.#${r.name}"),
                                                verticalAlignment = Alignment.CenterVertically,
                                            ) {
                                                Box(Modifier.width(26.dp), contentAlignment = Alignment.Center) {
                                                    DMono("#", dcs.primary, 14, bold = true)
                                                }
                                                Spacer(Modifier.width(10.dp))
                                                Text(streamed(r.name), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium, maxLines = 1, modifier = Modifier.weight(1f))
                                                if (r.mark.isNotEmpty()) Text(streamed(r.mark), color = dfaint, fontFamily = BpMono, fontSize = 11.sp, maxLines = 1)
                                            }
                                        }
                                    }
                                    if (uberBot == null && bots.isEmpty() && rooms.isEmpty()) {
                                        item("crew.empty") {
                                            Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 14.dp).testTag("crew.empty")) {
                                                Text(streamed(if (DataClient.listsLoaded) Msg.mobile_crew_empty else Msg.viewer_loading), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 14.sp)
                                            }
                                        }
                                    }
                                }
                                "focus" -> {
                                    if (execFocusEnabled && execFocusPending > 0) {
                                        item("focus.exec") {
                                            FocusHomeCard(pending = execFocusPending, onOpen = onFocus)
                                        }
                                    }
                                    if (partition.inboxEmpty) {
                                        if (!(execFocusEnabled && execFocusPending > 0)) {
                                            item("inbox.clear") {
                                                InboxAllClearRow(uberBot, open)
                                            }
                                        }
                                        inboxItems(quietInbox(partition.inbox), open, openSwarm, openProject = { showSec(it) }, menu = { secMenu = it })
                                    } else {
                                        inboxItems(partition.inbox, open, openSwarm, openProject = { showSec(it) }, menu = { secMenu = it }, asks = asks)
                                    }
                                }
                                else -> {
                                    if (!benchShows(partition.bench)) {
                                        val none = DataClient.projects.isEmpty()
                                        item("bench.empty") {
                                            if (!none) LaunchedEffect(DataClient.projects.size) { DataClient.loadSections() }
                                            Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                                                Text(streamed(if (DataClient.listsLoaded && none) Msg.android_projects_none else Msg.viewer_loading), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp)
                                                if (DataClient.listsLoaded && none) { Spacer(Modifier.height(12.dp)); DBtn(Msg.project_create, true, true, Modifier.testTag("home.add"), onClick = addProject) }
                                            }
                                        }
                                    } else {
                                        benchItems(partition.bench, open, { showSec(it) }, { secMenu = it }, { secRename = it }, openSwarm, { roomDelete = it }, openRoom)
                                    }
                                    if (hist.count > 0) {
                                        item("history") {
                                            Row(Modifier.fillMaxWidth().height(44.dp).clickable { DataClient.showHistory(!DataClient.historyOpen) }.padding(start = 12.dp).testTag("home.history"), verticalAlignment = Alignment.CenterVertically) {
                                                Icon(if (DataClient.historyOpen) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp))
                                                DMono(streamed(hist.title).uppercase(), dcs.onSurfaceVariant, 11, Modifier.weight(1f))
                                            }
                                        }
                                        items(hist.shown(DataClient.historyOpen), key = { "h:${it.id}" }) { t -> ThreadRow(t, { open(t.id) }) }
                                        if (DataClient.historyOpen && hist.next != null) item("history.more") {
                                            val more = rememberCoroutineScope()
                                            Row(Modifier.fillMaxWidth().height(36.dp).clickable { more.launch { DataClient.loadHistory(more = true) } }.padding(start = 34.dp).testTag("home.history.more"), verticalAlignment = Alignment.CenterVertically) { DMono(Msg.common_more, dfaint, 11) }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    ConnOverlayPill(hub)
                }
            }
        } else {
        if (DataClient.has("search")) Box(Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 8.dp)) { DField(q, { q = it }, Msg.android_search_hint, Modifier.testTag("home.searchfield")) }
        DLine()
        if (DataClient.locks.isNotEmpty()) LocksStrip(open)
        if (q.isNotBlank() && DataClient.has("search")) { SearchResults(q, open); return@Column }
        val botThreads = DataClient.bots.map { it.thread }.toSet()
        val projects = DataClient.projects; val swarmsOn = Swarms.on()
        // a swarm's members are left out of their project's list: the project shows the swarm once (feature swarm)
        val threads = DataClient.threads.filter { !it.archived && it.id !in botThreads && !it.history && !(swarmsOn && it.swarm.isNotEmpty()) }
        val hist = DataClient.history
        Box(Modifier.weight(1f).fillMaxWidth()) {
        if (projects.isEmpty() && threads.isEmpty() && hist.count == 0) {
            // no project yet: Bub still leads the list; the empty state and Add a project come under it
            LazyColumn(Modifier.fillMaxSize().testTag("home.list")) {
                items(DataClient.bots.filter { it.uber && it.thread.isNotEmpty() }, key = { "u:${it.id}" }) { b -> SidebarRow("@", b.name, onMachine(Msg.android_kind_uberbot, b.mark), lead = botCat(b)) { open(b.thread) } }
                item("empty") {
                    Column(Modifier.fillMaxWidth().padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(streamed(if (DataClient.listsLoaded) Msg.android_projects_none else Msg.viewer_loading), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp)
                        if (DataClient.listsLoaded) { Spacer(Modifier.height(12.dp)); DBtn(Msg.project_create, true, true, onClick = addProject) }
                    }
                }
            }
        } else LazyColumn(Modifier.fillMaxSize().testTag("home.list"), state = listState) {
            val uber = DataClient.bots.filter { it.uber && it.thread.isNotEmpty() }
            items(uber, key = { "u:${it.id}" }) { b -> SidebarRow("@", b.name, onMachine(Tr.t(b.note).ifEmpty { Msg.android_kind_uberbot }, b.mark), lead = botCat(b)) { open(b.thread) } }
            var at = uber.size; rowOf.clear()
            for (p in projects) {
                val closed = p.id in shut
                rowOf[p.id] = at; at += 1
                val sw = if (swarmsOn) SwarmUi.live(Swarms.all, p.id) else emptyList()
                if (!closed) { at += sw.size }
                if (!closed) { val g0 = ThreadGroups.split(threads, p.id); val n0 = ThreadGroups.count(p.settledCount, g0.settled.size); at += ThreadGroups.tree(g0.active, g0.all, treeOpen).size + (if (g0.active.isEmpty() && n0 == 0 && sw.isEmpty()) 1 else 0) + (if (n0 > 0) 1 else 0)
                    if (n0 > 0 && p.id in DataClient.settledOpen) at += ThreadGroups.tree(g0.settled, g0.all, treeOpen).size + (if (p.id in DataClient.settledMore) 1 else 0) }
                item(key = "p:${p.id}") {
                    Row(Modifier.fillMaxWidth().height(40.dp).background(if (flash == p.id) dcs.primary.copy(alpha = .18f) else Color.Transparent).combinedClickable(onClick = {
                        shut = if (closed) shut - p.id else shut + p.id; prefs.edit().putStringSet("projects.shut", shut).apply()
                    }, onLongClick = { projMenu = p; projSheet = true }).padding(start = 10.dp, end = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                        Icon(if (closed) Icons.Default.ChevronRight else Icons.Default.ExpandMore, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp))
                        // a project named Backplane: the app's own logo (the hub's `backplane`, which no badge sheet offers)
                        if (p.icon == "backplane") androidx.compose.foundation.Image(androidx.compose.ui.res.painterResource(if (dcs.background.luminance() > 0.5f) R.drawable.brand_light else R.drawable.brand_dark), null, Modifier.size(15.dp).testTag("proj.logo.${p.id}"))
                        // the project's icon in its colour (the hub's; an unknown name is the folder)
                        else Icon(badgeGlyph(p.icon), null, tint = runCatching { androidx.compose.ui.graphics.Color(android.graphics.Color.parseColor(p.css)) }.getOrDefault(dok), modifier = Modifier.size(15.dp).testTag("proj.badge.${p.id}"))
                        Spacer(Modifier.width(8.dp))
                        DMono(streamed(p.title).uppercase(), dcs.onSurfaceVariant, 12)
                        // another machine's project says where it is ("on desktop"); one that is also on a linked machine says so ("also on desktop")
                        val where = p.mark?.let { Msg.android_machine_on(it.short) + if (it.away) " · " + Msg.android_away else "" } ?: SidebarText.machineLine(p.also)
                        if (where.isNotEmpty()) { Spacer(Modifier.width(8.dp)); DMono(where, dfaint, 11, Modifier.testTag("proj.where.${p.id}")) }
                        Spacer(Modifier.weight(1f))
                        if (p.waiting > 0) { DMono("${p.waiting}", dcs.error, 11, bold = true); Spacer(Modifier.width(6.dp)) }
                        IconButton(onClick = { if (p.newOn.size > 1) pickNew = p else newThread(p.id) }, modifier = Modifier.size(40.dp).testTag("proj.new.${p.id}")) { Icon(Icons.Default.Add, Msg.android_thread_new_in(p.title), tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp)) }
                    }
                }
                if (!closed) {
                    items(sw, key = { "s:${it.id}" }) { x -> SwarmRow(x) { openSwarm(x.id) } }
                    val g = ThreadGroups.split(threads, p.id)
                    val n = ThreadGroups.count(p.settledCount, g.settled.size)
                    items(ThreadGroups.tree(g.active, g.all, treeOpen), key = { "t:${it.t.id}" }) { r -> TreeRow(r, treeOpen, { treeOpen = it; prefs.edit().putStringSet("tree.open", it).apply() }, open) }
                    if (g.active.isEmpty() && n == 0 && sw.isEmpty()) item("none:${p.id}") { DMono(Msg.android_threads_none, dfaint, 12, Modifier.padding(start = 34.dp, top = 6.dp, bottom = 8.dp)) }
                    if (n > 0) {
                        val on = p.id in DataClient.settledOpen
                        item("settled:${p.id}") {
                            Row(Modifier.fillMaxWidth().height(32.dp).clickable { DataClient.setSettledOpen(p.id, !on) }.padding(start = 28.dp).testTag("home.settled.${p.id}"), verticalAlignment = Alignment.CenterVertically) {
                                Icon(if (on) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(14.dp)); Spacer(Modifier.width(6.dp)); DMono(ThreadGroups.title(n), dfaint, 11)
                            }
                        }
                        if (on) {
                            items(ThreadGroups.tree(g.settled, g.all, treeOpen), key = { "t:${it.t.id}" }) { r -> TreeRow(r, treeOpen, { treeOpen = it; prefs.edit().putStringSet("tree.open", it).apply() }, open) }
                            if (p.id in DataClient.settledMore) item("settled.more:${p.id}") {
                                val more = rememberCoroutineScope()
                                Row(Modifier.fillMaxWidth().height(32.dp).clickable { more.launch { DataClient.loadSettled(p.id, more = true) } }.padding(start = 34.dp).testTag("home.settled.more.${p.id}"), verticalAlignment = Alignment.CenterVertically) { DMono(Msg.common_more, dfaint, 11) }
                            }
                        }
                    }
                }
            }
            val known = projects.map { it.id }.toSet()
            items(threads.filter { it.project !in known }, key = { "t:${it.id}" }) { t -> ThreadRow(t, { open(t.id) }) }
            // Conversation history: the old Scratch chats. Its row opens or shuts the list; a chat that wants attention always has its row; nothing starts here
            if (hist.count > 0) {
                item("history") {
                    Row(Modifier.fillMaxWidth().height(40.dp).clickable { DataClient.showHistory(!DataClient.historyOpen) }.padding(start = 10.dp).testTag("home.history"), verticalAlignment = Alignment.CenterVertically) {
                        Icon(if (DataClient.historyOpen) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp))
                        DMono(streamed(hist.title).uppercase(), dcs.onSurfaceVariant, 12, Modifier.weight(1f))
                    }
                }
                items(hist.shown(DataClient.historyOpen), key = { "h:${it.id}" }) { t -> ThreadRow(t, { open(t.id) }) }
                if (DataClient.historyOpen && hist.next != null) item("history.more") {
                    val more = rememberCoroutineScope()
                    Row(Modifier.fillMaxWidth().height(32.dp).clickable { more.launch { DataClient.loadHistory(more = true) } }.padding(start = 34.dp).testTag("home.history.more"), verticalAlignment = Alignment.CenterVertically) { DMono(Msg.common_more, dfaint, 11) }
                }
            }
            val bots = DataClient.bots.filter { !it.uber }
            if (bots.isNotEmpty()) { item("bots") { DMono(Msg.plane_heading_bots, dfaint, 11, Modifier.fillMaxWidth().padding(start = 12.dp, top = 12.dp, bottom = 4.dp)) }
                items(bots, key = { "b:${it.id}" }) { b -> SidebarRow("@", b.name, onMachine(Msg.android_kind_bot, b.mark), onLong = if (b.delete) ({ botDelete = b }) else null, lead = botCat(b)) { if (b.thread.isNotEmpty()) open(b.thread) } } }
            if (DataClient.rooms.isNotEmpty()) { item("rooms") { DMono(Msg.plane_heading_rooms, dfaint, 11, Modifier.fillMaxWidth().padding(start = 12.dp, top = 12.dp, bottom = 4.dp)) }
                items(DataClient.rooms, key = { "r:${it.id}" }) { r -> SidebarRow("#", r.name, onMachine(Msg.android_kind_room, r.mark), onLong = if (r.delete) ({ roomDelete = r }) else null) { openRoom(r) } } }
        }
        ConnOverlayPill(hub)
        }
        } // end !sectioned
        // Delete bot (a long press on a bot the hub offers it for): asked first, then `bot.delete`
        botDelete?.let { b -> BotDeleteDialog(b) { botDelete = null } }
        // Delete room (a long press on a room the hub offers it for): asked first, then `room.delete`
        roomDelete?.let { r ->
            val del = rememberCoroutineScope()
            AlertDialog(shape = dShapeDialog, onDismissRequest = { roomDelete = null }, title = { Text(streamed(Msg.native_bot_delete_ask(r.name))) },
                confirmButton = { TextButton({ roomDelete = null; del.launch { runCatching { DataClient.roomDelete(r.id) } } }, Modifier.testTag("room.delete.yes")) { Text(Msg.rooms_delete, color = dcs.error) } },
                dismissButton = { TextButton({ roomDelete = null }) { Text(Msg.common_cancel) } })
        }
        projMenu?.let { ProjectMenus(it, projSheet, { newSwarm = it }) { projSheet = false } }
        newSwarm?.let { pr -> NewSwarmSheet(pr.id, { newSwarm = null }) { openSwarm(it) } }
        secMenu?.let { SectionProjectMenu(it, { pid -> secNewSwarm = pid }) { secMenu = null } }
        secNewSwarm?.let { pid -> NewSwarmSheet(pid, { secNewSwarm = null }) { openSwarm(it) } }
        secRename?.let { SectionRename(it) { secRename = null } }
        pickNew?.let { p -> ActionSheet(p.title, p.newOn, { it.label }, { it.displayLabel }, { pickNew = null }) { newThread(it.value) } }
    }
}

@Composable
private fun MenuHead(text: String) = DMono(text, dfaint, 11, Modifier.padding(start = 14.dp, end = 14.dp, top = 8.dp, bottom = 4.dp))
/** The title menu's machines: which one's work the lists show, in the hub's own labels (none with no linked machine). */
@Composable
private fun MachineItems(dismiss: () -> Unit) {
    val chips = DataClient.chips; if (chips.isEmpty()) return
    MenuHead(Msg.machines_switch_show)
    chips.forEach { c ->
        DropdownMenuItem(
            { Text(streamed(c.displayLabel), fontFamily = BpUi, color = if (c.away) dcs.onSurfaceVariant else dcs.onSurface, fontWeight = if (c.on) FontWeight.Medium else FontWeight.Normal, maxLines = 1, overflow = TextOverflow.Ellipsis) },
            { dismiss(); DataClient.pickMachine(c.value) },
            Modifier.testTag("home.machine.${c.value.ifEmpty { "all" }}"),
            leadingIcon = { if (c.on) Icon(Icons.Default.Check, null, tint = dcs.primary, modifier = Modifier.size(16.dp)) else Spacer(Modifier.size(16.dp)) },
            trailingIcon = {
                // a hollow square with the word: not told by colour alone
                if (c.away) Row(verticalAlignment = Alignment.CenterVertically) { Box(Modifier.size(7.dp).border(1.dp, dwarn)); Spacer(Modifier.width(6.dp)); DMono(Msg.fleet_offline, dwarn, 11) }
                else if (c.value == "@here") DMono(Msg.machines_switch_this, dfaint, 11)
            },
        )
    }
    DLine()
}
/** The machine mark of a row: its short name, quiet; dimmer with "away" when that machine did not answer. */
@Composable
private fun MarkText(m: DMark?, tag: String = "") { if (m != null) { DMono(m.short + if (m.away) " · " + Msg.android_away else "", dfaint, 11, Modifier.testTag(tag)); Spacer(Modifier.width(6.dp)) } }

@Composable
internal fun ThreadRowPublic(t: DThread, onClick: () -> Unit) = ThreadRow(t, onClick)
@Composable
private fun TreeRow(r: ThreadGroups.Node, openSet: Set<String>, setOpen: (Set<String>) -> Unit, open: (String) -> Unit) {
    val on = r.t.id in openSet
    ThreadRow(r.t, { open(r.t.id) }, r.depth, r.kids, on) { setOpen(if (on) openSet - r.t.id else openSet + r.t.id) }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ThreadRow(t: DThread, onClick: () -> Unit, depth: Int = 0, kids: Int = 0, open: Boolean = false, toggle: () -> Unit = {}) {
    var menu by remember { mutableStateOf(false) }
    ThreadMenus(t, menu, { menu = false })
    // a subagent or subthread sits one step in under its parent; a parent's chevron (left of its dot, where the project's is) shows or hides its children
    LaunchedEffect(t.id) { DataClient.prefetch(t.id) } // read ahead while it shows (the iOS app's onAppear)
    Row(Modifier.fillMaxWidth()
        // the finger going down reads it again: by the tap's end the thread is usually here (the person: the phone must be fast, 09-26, 11-05)
        .pointerInput(t.id) { awaitEachGesture { awaitFirstDown(requireUnconsumed = false); DataClient.prefetch(t.id, touch = true) } }
        .combinedClickable(onClick = onClick, onLongClick = { menu = true }).padding(start = (8 + 16 * depth.coerceAtMost(4)).dp, end = 12.dp).alpha(if (t.mark?.away == true) .5f else if (t.settled) .55f else 1f).testTag("row.${t.id}"), verticalAlignment = Alignment.Top) {
        Box(Modifier.width(22.dp).height(36.dp).then(if (kids > 0) Modifier.clickable(onClick = toggle).testTag("row.kids.${t.id}") else Modifier), contentAlignment = Alignment.Center) {
            if (kids > 0) Icon(if (open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, if (open) Msg.android_kids_hide(kids) else Msg.android_kids_show(kids), tint = dfaint, modifier = Modifier.size(16.dp))
        }
        Box(Modifier.padding(top = 14.dp)) { StatusDot(t) }
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (t.pinned) { Icon(Icons.Default.PushPin, Msg.tools_pinned, tint = dcs.primary, modifier = Modifier.size(11.dp)); Spacer(Modifier.width(5.dp)) }
                if (t.provider.isNotEmpty()) { ProviderMark(t.provider, 12.dp); Spacer(Modifier.width(6.dp)) }
                Text(streamed(t.title.ifEmpty { Msg.thread_new }), color = dcs.onSurface, fontSize = 15.sp, fontFamily = BpUi, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (t.preview.isNotEmpty()) Text(streamed(t.preview.replace("**", "").replace("`", "")), color = dfaint, fontSize = 13.sp, fontFamily = BpUi, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Spacer(Modifier.width(8.dp))
        Row(Modifier.padding(top = 9.dp), verticalAlignment = Alignment.CenterVertically) {
            if (kids > 0 && !open) { DMono("$kids", dfaint, 11, Modifier.testTag("row.kidcount.${t.id}")); Spacer(Modifier.width(6.dp)) }
            if (t.waiting > 0) { DMono("${t.waiting}", dcs.error, 11, bold = true); Spacer(Modifier.width(6.dp)) }
            MarkText(t.mark, "row.mark.${t.id}")
            DMono(dAgo(t.updatedAt), dfaint)
        }
    }
}

// ---- thread
// The thread's background work: a head that folds, its rows, and the Release, Cancel or Stop a row offers. Open while any is at work.
@Composable
private fun WorkPanel(id: String, w: DWork) {
    var chosen by remember(id) { mutableStateOf<Boolean?>(null) }
    val open = chosen ?: (w.live > 0)
    Column(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp).testTag("thread.work")) {
        DMono(Msg.android_work_head(Tr.t(w.word)).uppercase(), dcs.onSurfaceVariant, 11, Modifier.fillMaxWidth().clickable { chosen = !open }.testTag("thread.work.head"))
        val openSub = LocalOpenSub.current
        if (open) w.rows.forEach { r ->
            // a subagent's row opens its own view (feature subview)
            val sub = r.key.isNotEmpty() && DataClient.has("subview")
            Row(Modifier.fillMaxWidth().clickable(enabled = sub) { openSub(r.key) }.padding(top = 4.dp).testTag(if (sub) "thread.work.sub.${r.key}" else "thread.work.row"), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) { DMono(r.title, dcs.onSurface, 12); if (r.meta.isNotEmpty()) DMono(Tr.t(r.meta), dfaint, 11); DMono(Tr.t(r.doing.ifEmpty { "${r.kind} · ${r.state}" }), dfaint, 11) }
                if (sub) { Icon(Icons.Default.ChevronRight, Msg.android_open, tint = dcs.primary, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(4.dp)) }
                if (r.label.isNotEmpty()) DBtn(Tr.t(r.label), false, modifier = Modifier.testTag("thread.work.${r.act}.${r.value}")) { if (r.act == "open-thread") DataClient.openLink("backplane://thread/${r.value}", id) else DataClient.workAct(id, r) }
            }
        }
    }
}

// Who holds each lock, on the home list; a tap opens the holder's thread.
@Composable
private fun LocksStrip(open: (String) -> Unit) {
    Column(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp).testTag("home.locks")) {
        DMono(Msg.plane_heading_locks, dcs.onSurfaceVariant, 11)
        DataClient.locks.forEach { l ->
            Row(Modifier.fillMaxWidth().clickable(enabled = l.thread.isNotEmpty()) { open(l.thread) }.padding(top = 3.dp).testTag("home.lock.${l.name}"), verticalAlignment = Alignment.CenterVertically) {
                DMono(l.name, dcs.onSurface, 12); Spacer(Modifier.width(8.dp)); DMono(Tr.t(l.line), dfaint, 11, Modifier.weight(1f)); if (l.waiting > 0) DMono(Msg.android_lock_waiting(l.waiting), dfaint, 11)
            }
        }
    }
}

private fun planPhaseLabel(pm: DPlanMode): String = when (pm.phase) {
    "armed" -> if (pm.scope == "once") Msg.gpui_planmode_chip_once else Msg.gpui_mgmt_plan_tab
    "planning" -> Msg.gpui_planmode_top_planning
    "pending" -> Msg.gpui_planmode_chip_review
    "executing" -> Msg.gpui_planmode_chip_building
    else -> Msg.gpui_mgmt_plan_tab
}

private fun planBannerText(pm: DPlanMode): String = when (pm.phase) {
    "armed" -> if (pm.scope == "once") Msg.gpui_planmode_bar_once else Msg.gpui_planmode_bar_always
    "planning" -> Msg.gpui_planmode_bar_planning
    "pending" -> Msg.gpui_planmode_bar_pending
    "executing" -> Msg.gpui_planmode_bar_executing
    else -> ""
}

@Composable
private fun planModeTint(pm: DPlanMode?): Color = when (pm?.phase) {
    "armed", "planning", "pending" -> dinput
    "executing" -> dok
    else -> dcs.primary
}

@Composable
private fun StateStrip(t: DThread, hub: () -> Unit = {}) {
    val pm = effectivePlanMode(t)
    val offline = DataClient.conn == DataClient.Conn.OFFLINE && DataClient.restartText == null
    val connecting = DataClient.conn == DataClient.Conn.CONNECTING && DataClient.restartText == null
    Column(Modifier.background(dcs.surfaceVariant)) {
        Row(Modifier.fillMaxWidth().height(32.dp).padding(start = 12.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            DMono(Msg.android_state_head, dfaint); Spacer(Modifier.width(8.dp)); StatusDot(t, 6); Spacer(Modifier.width(6.dp)); DMono(statusLabel(dStatusWord(t)), dcs.onSurface, modifier = Modifier.testTag("thread.state"))
            if (pm != null && pm.isActive) {
                val ptint = planModeTint(pm)
                Spacer(Modifier.width(8.dp))
                DMono(
                    planPhaseLabel(pm),
                    ptint,
                    10,
                    Modifier.border(BorderStroke(1.dp, ptint), CircleShape).padding(horizontal = 7.dp, vertical = 1.dp).testTag("thread.planmode"),
                    bold = true,
                )
            }
            Spacer(Modifier.weight(1f))
            if (offline || connecting) {
                Row(
                    Modifier
                        .padding(end = if (DataClient.has("actions")) 6.dp else 0.dp)
                        .testTag(if (connecting) "conn.reconnecting" else "conn.strip"),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    DDot(if (connecting) dwarn else dcs.error, 6)
                    Spacer(Modifier.width(5.dp))
                    DMono(
                        if (connecting) Msg.mobile_conn_reconnecting else Msg.android_offline_word,
                        dcs.onSurfaceVariant,
                        10,
                    )
                    if (offline) {
                        Spacer(Modifier.width(6.dp))
                        DMono(Msg.android_hub, dcs.primary, 10, Modifier.testTag("conn.hub").clickable(onClick = hub).padding(horizontal = 4.dp, vertical = 4.dp), bold = true)
                    }
                }
            }
            if (DataClient.has("actions")) {
                StripCell(if (t.pinned) Msg.menu_unpin else Msg.menu_pin, t.pinned) { DataClient.threadAct(t.id, if (t.pinned) "unpin" else "pin") }
                StripCell(if (t.settled) Msg.android_unsettle else Msg.menu_settle, t.settled) { DataClient.threadAct(t.id, if (t.settled) "unsettle" else "settle") }
            }
        }
        DLine()
    }
}
@Composable private fun StripCell(label: String, on: Boolean, run: () -> Unit) {
    Box(Modifier.width(1.dp).fillMaxHeight().background(dcs.outlineVariant))
    Box(Modifier.fillMaxHeight().clickable(onClick = run).padding(horizontal = 10.dp), contentAlignment = Alignment.Center) { DMono(label, if (on) dcs.primary else dcs.onSurfaceVariant) }
}

@Composable
private fun ThreadScreen(id: String, viewer: () -> Unit, hub: () -> Unit, go: (String) -> Unit, settings: () -> Unit, openProject: (DSecRow) -> Unit = {}, back: () -> Unit) {
    // the chat's own terminal (feature termChat): a project thread's in its folder, a bot's chat (the uberbot's too) in the home folder
    val ct = rememberChatTerm(RunInTerminal.threadKey(id))
    var browsing by rememberSaveable(id, DataClient.usingKey) { mutableStateOf(false) }
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    // Keep the list and draft mounted. The activity already applies safe and keyboard insets.
    Box(Modifier.fillMaxSize()) {
        Box(if (browsing) Modifier.clearAndSetSemantics {} else Modifier) {
            CompositionLocalProvider(LocalChatTerm provides ct) {
                ThreadBody(id, viewer, hub, go, settings, openProject, back, ct) {
                    focus.clearFocus()
                    browsing = true
                }
            }
        }
        if (browsing) DataClient.threads.firstOrNull { it.id == id }?.let { thread ->
            BackHandler { browsing = false }
            Surface(Modifier.fillMaxSize()) { BrowserTab(thread, { browsing = false }, true) }
        }
    }
}

/** Where the reader was in one thread, scrolled up, while a page opened over it is on screen. In memory only: leaving the thread forgets it. */
internal class ReadingPlace {
    private var thread = ""
    private var at: ScrollAnchor? = null
    fun leave(id: String, place: ScrollAnchor?) { thread = id; at = place }
    fun keepFor(id: String?) { if (id != thread) { thread = ""; at = null } }
    fun of(id: String): ScrollAnchor? = at.takeIf { id == thread }
}

internal object ThreadScroll {
    // two screens ahead, so a page is here before a fling is
    fun inRunway(following: Boolean, first: Int, visible: Int): Boolean =
        !following && visible > 0 && first <= (visible * 2).coerceIn(8, 32)

    fun canRestore(following: Boolean, moving: Boolean, anchor: String): Boolean =
        !following && !moving && anchor.isNotEmpty()

    fun canFollowTail(following: Boolean, moving: Boolean): Boolean = following && !moving

    fun shouldFollow(following: Boolean, moving: Boolean, canScrollForward: Boolean): Boolean =
        if (moving) !canScrollForward else following
}

/**
 * Decides when the next older page is asked for as the reader scrolls up (iOS: ThreadScrollLogic.OlderGate). One page per cursor, and a
 * bounded chain of pages that add little height (folded runs), so a parked reader never pulls a whole history. A new drag starts a new chain.
 */
internal class OlderGate(private val maxChain: Int = 4) {
    private var chained = 0
    private var asked: String? = null
    private var drag = 0

    /** [inside]: near the top. [ready]: the connection allows a request now (false while a failure waits for Retry). */
    fun shouldAsk(inside: Boolean, ready: Boolean, cursor: String?, drag: Int): Boolean {
        if (drag != this.drag) { this.drag = drag; chained = 0; asked = null }
        if (!inside) { chained = 0; asked = null; return false }
        if (!ready) { asked = null; return false }
        if (cursor == null || cursor == asked || chained >= maxChain) return false
        asked = cursor
        chained++
        return true
    }
}

/** What was last composed: the rows the list has once it is laid out, and the cursor that goes with them. The two are read together: a cursor newer
 *  than the layout would have a page asked for from where the reader was before the last one landed. */
private class OlderPlaced(val keys: List<Any>, val extra: Int, val cursor: String?) {
    fun laidOut(info: androidx.compose.foundation.lazy.LazyListLayoutInfo): Boolean = info.viewportSize.height > 0 && info.totalItemsCount == keys.size + extra &&
        info.visibleItemsInfo.all { it.index >= keys.size || it.key == keys[it.index] }
}

private data class OlderRunway(val settled: Boolean, val inside: Boolean, val underfilled: Boolean, val ready: Boolean, val cursor: String?, val drag: Int)

/** The room changed (a fold, a rotation, the keyboard): a reader at the end is at it in the same frame. A list by itself keeps its top row where it was. */
private fun Modifier.keepsEnd(state: androidx.compose.foundation.lazy.LazyListState, following: () -> Boolean, items: () -> Int): Modifier = composed {
    val room = remember(state) { longArrayOf(-1) }
    layout { list, space ->
        val now = space.maxWidth.toLong() shl 32 or space.maxHeight.toLong()
        if (room[0] != now) {
            androidx.compose.runtime.snapshots.Snapshot.withoutReadObservation {
                if (room[0] >= 0 && items() > 0 && ThreadScroll.canFollowTail(following(), state.isScrollInProgress)) state.requestScrollToItem(items() - 1, Int.MAX_VALUE)
            }
            room[0] = now
        }
        val placed = list.measure(space)
        layout(placed.width, placed.height) { placed.place(0, 0) }
    }
}

/** Debug builds say how far from its end a thread opened, for scripts/mobile/android-open-at-end.py. [from] counts from the thread's first frame. */
private suspend fun logDistanceFromEnd(id: String, state: androidx.compose.foundation.lazy.LazyListState) {
    val from = withFrameMillis { it }; var worst = 0; var first = -1; var next = 0
    val marks = longArrayOf(500, 1000, 3000, 10000)
    while (next < marks.size) {
        val t = withFrameMillis { it } - from
        val info = state.layoutInfo; val last = info.visibleItemsInfo.lastOrNull()
        if (last != null) {
            // items under the last one on screen have no measured height: each counts as a screen
            val gap = (last.offset + last.size - info.viewportEndOffset + info.afterContentPadding).coerceAtLeast(0) + (info.totalItemsCount - 1 - last.index) * info.viewportSize.height
            if (first < 0) first = gap
            worst = maxOf(worst, gap)
            if (t >= marks[next]) { android.util.Log.i("bp-end", "thread=$id t=${marks[next]} gap=$gap first=$first worst=$worst items=${info.totalItemsCount}"); next++ }
        } else if (t >= marks[next]) next++
    }
}

/** Older pages load unseen. This says so only when one is slow, and offers Retry only when one failed. Over the rows, not one of them, so it moves nothing. */
@Composable
private fun OlderNotice(id: String, modifier: Modifier) {
    val failed = id in DataClient.olderFailed; val loading = id in DataClient.olderLoading
    var slow by remember(id) { mutableStateOf(false) }
    LaunchedEffect(id, loading) { slow = false; if (loading) { kotlinx.coroutines.delay(350); slow = true } }
    if (!failed && !(loading && slow)) return
    Row(
        modifier.padding(top = 8.dp).clip(CircleShape).background(dcs.surface).border(BorderStroke(1.dp, dcs.outlineVariant), CircleShape).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(if (failed) Msg.thread_older_failed else Msg.thread_older_loading, color = dcs.onSurfaceVariant, fontSize = 13.sp, modifier = Modifier.padding(vertical = 8.dp))
        if (failed) Text(
            Msg.tools_retry, color = dcs.primary, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clickable { if (DataClient.conn == DataClient.Conn.ONLINE) DataClient.loadOlder(id, retry = true) else if (DataClient.conn == DataClient.Conn.OFFLINE) DataClient.connect() }
                .padding(horizontal = 12.dp, vertical = 12.dp).testTag("thread.older.retry"),
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ThreadBody(id: String, viewer: () -> Unit, hub: () -> Unit, go: (String) -> Unit, settings: () -> Unit, openProject: (DSecRow) -> Unit, back: () -> Unit, chatTerm: ChatTerm?, openBrowser: () -> Unit) {
    val scope = rememberCoroutineScope()
    DisposableEffect(id) { DataClient.openThread(id); onDispose { DataClient.closeThread(id) } }
    val thread = DataClient.threads.firstOrNull { it.id == id }
    // what cannot be delivered right away waits in the strip over the composer, not in the conversation: the hub's rows (a far thread's
    // held messages, a queued one), then this phone's own outbox (written with the socket down). A turn running is no reason to wait.
    val queue = (DataClient.queues[id] ?: emptyList()) + DataClient.outboxRows(id)
    val all = DataClient.entries[id] ?: emptyList()
    val list = remember(all, queue) { if (queue.isEmpty()) all else { val q = queue.map { it.msg }.toSet(); all.filter { it.id !in q && (it.clientId == null || it.clientId !in q) } } }
    val running = thread?.state == "working" || thread?.state == "asking"
    var openRuns by remember(id) { mutableStateOf(emptySet<String>()) }
    var splitRuns by remember(id) { mutableStateOf(emptySet<String>()) } // every run opened on this visit (DataFold.rows)
    val rows = remember(list, running, splitRuns) { DataFold.rows(list, running, splitRuns) }
    val shownFolds = remember(id) { HashSet<String>() }
    val rowKeys = remember(rows) { DataFold.keys(rows, shownFolds) }
    val paras = DataClient.paras(id) // the reply being written, as far as it is
    val itemCount = rowKeys.size + paras.size + (if (list.isEmpty() && paras.isEmpty() && DataClient.listsLoaded) 1 else 0) + (if (thread?.state == "working") 1 else 0)
    // Opens at the end of the newest item, in its first frame. Only Back from a page over this thread finds the reader where they were.
    val place = remember(id) { DataClient.readingPlace.of(id) }
    val returning = remember(id) { SnapshotCache.resolveScrollAnchorIndex(place, rows) }
    val state = remember(id) {
        val (index, offset) = returning ?: ((itemCount - 1).coerceAtLeast(0) to Int.MAX_VALUE)
        androidx.compose.foundation.lazy.LazyListState(index, offset)
    }
    if (rows.isNotEmpty()) {
        SideEffect { DataClient.markFirstCachedPaint("thread:$id", rows.size) }
    }
    // the reader's place: the list follows the newest row only while they are at the end of it
    val follow = remember(id) { mutableStateOf(returning == null) }
    var stick by follow
    val opened = remember(id) { DataClient.newest }
    LaunchedEffect(state, DataClient.newest) { if (DataClient.newest != opened) { state.jumpToLatest { state.chatEnd() }; stick = true } }
    // what comes in shows in the frame it comes in, the first rows too: the list is at its end before it is measured, not a frame later
    val laidOut = remember(id) { arrayOf<Any?>(rows, paras, itemCount) }
    SideEffect {
        if (laidOut[0] !== rows || laidOut[1] != paras || laidOut[2] != itemCount) {
            laidOut[0] = rows; laidOut[1] = paras; laidOut[2] = itemCount
            if (itemCount > 0 && ThreadScroll.canFollowTail(stick, state.isScrollInProgress)) state.requestScrollToItem(itemCount - 1, Int.MAX_VALUE)
        }
    }
    var anchoredEntryId by remember(id) { mutableStateOf(place?.entryId ?: "") }
    var anchoredOffsetPx by remember(id) { mutableStateOf(place?.offsetPx ?: 0) }
    val latestRows by rememberUpdatedState(rows)
    LaunchedEffect(state, id) {
        // During motion observe only edge transitions. Reading the pixel
        // offset here on every tick used to write two Compose states per frame.
        snapshotFlow { state.isScrollInProgress to state.canScrollForward }
            .collect { (moving, more) ->
                if (moving) {
                    DataClient.markFirstLocalAction("thread_scroll")
                } else {
                    val entryId = SnapshotCache.captureAnchorEntryId(state.firstVisibleItemIndex, latestRows)
                    if (entryId.isNotEmpty()) {
                        anchoredEntryId = entryId
                        anchoredOffsetPx = state.firstVisibleItemScrollOffset
                    } else anchoredEntryId = "" // reading the unfinished reply: its message takes its place in the list, nothing to go back to
                }
            }
    }
    DisposableEffect(id) {
        onDispose {
            val entryId = SnapshotCache.captureAnchorEntryId(state.firstVisibleItemIndex, latestRows).ifEmpty { anchoredEntryId }
            DataClient.readingPlace.leave(id, if (stick || entryId.isEmpty()) null else ScrollAnchor(entryId, state.firstVisibleItemScrollOffset))
        }
    }
    val owner = androidx.lifecycle.compose.LocalLifecycleOwner.current
    if (BuildConfig.DEBUG) LaunchedEffect(state, id, owner) { owner.lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) { logDistanceFromEnd(id, state) } }
    // older pages load as the reader nears the top (matching Web & GPUI); each drag may load on
    var drags by remember(id) { mutableIntStateOf(0) }
    LaunchedEffect(state, id) {
        var held = false
        launch { state.interactionSource.interactions.collect { if (it is androidx.compose.foundation.interaction.DragInteraction) { held = it is androidx.compose.foundation.interaction.DragInteraction.Start; if (held) drags++ } } }
        // TalkBack and a keyboard scroll with no finger down; the app's own moves (scrollToItem) are jumps, not scrolls back
        snapshotFlow { state.isScrollInProgress && state.lastScrolledBackward }.collect { if (it && !held) drags++ }
    }
    val placed by rememberUpdatedState(OlderPlaced(rowKeys, itemCount - rowKeys.size, DataClient.older[id]))
    LaunchedEffect(state, id) {
        val gate = OlderGate(); val fill = OlderGate(maxChain = 5)
        fun look(): OlderRunway {
            val info = state.layoutInfo
            val now = placed; val settled = now.laidOut(info)
            // no rows at all is part-empty too: a page may hold only what is not shown (DataFold.rows)
            val under = settled && !state.canScrollForward && !state.canScrollBackward
            return OlderRunway(
                settled, under || settled && ThreadScroll.inRunway(stick, state.firstVisibleItemIndex, info.visibleItemsInfo.size), under,
                DataClient.conn != DataClient.Conn.CONNECTING && id !in DataClient.olderFailed, now.cursor, drags,
            )
        }
        snapshotFlow { look() }.collect {
            // decided once a page that just landed is laid out: until then the reader still looks to be at the top
            repeat(2) { withFrameNanos { } }
            val at = look()
            if (!at.settled) return@collect // rows on their way in: the list says so once they are laid out
            val ask = if (at.drag > 0) gate.shouldAsk(at.inside, at.ready, at.cursor, at.drag)
                // no one has scrolled: only fill a screen that folded or short rows leave part empty
                else fill.shouldAsk(at.underfilled, at.ready && DataClient.conn == DataClient.Conn.ONLINE, at.cursor, 0)
            if (ask) DataClient.loadOlder(id)
        }
    }
    // preserve scroll anchor by stable entry ID + pixel offset whenever rows change (older prepend OR reconnect delta) while scrolled up
    LaunchedEffect(rows.firstOrNull()?.id, rows.size) {
        if (ThreadScroll.canRestore(stick, state.isScrollInProgress, anchoredEntryId)) {
            val resolved = SnapshotCache.resolveScrollAnchorIndex(ScrollAnchor(anchoredEntryId, anchoredOffsetPx), rows)
            if (resolved != null && (state.firstVisibleItemIndex != resolved.first || state.firstVisibleItemScrollOffset != resolved.second)) {
                state.scrollToItem(resolved.first, resolved.second)
            }
        }
    }
    @OptIn(ExperimentalLayoutApi::class)
    val imeUp = WindowInsets.isImeVisible
    val field = DataClient.field(id); val draft = field.text
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val pending = remember(id) { DataClient.pendingImages(id) }
    var notice by remember(id) { mutableStateOf("") }
    val micAsk = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) { notice = ""; DataVoice.press(id) } else notice = Msg.android_mic_off
    }
    val dictate = DataVoice.available
    LaunchedEffect(id, DataClient.conn, dictate) { if (dictate && DataClient.conn == DataClient.Conn.ONLINE) DataVoice.refresh(id) }
    DisposableEffect(id) { DataVoice.open(id); onDispose { DataVoice.open("") } }
    // the masked box: a name ("" for a new one) while open; the value stays in this box until Save
    var box by remember(id) { mutableStateOf<String?>(null) }
    // /project's folder that holds something: Add existing adds it as it is
    var existing by remember(id) { mutableStateOf<Pair<String, String>?>(null) }
    LaunchedEffect(id) { DataClient.refreshSecretAsks(id) }
    // what the hub said of the draft's reference words goes with this screen (a skill installed, a thread named since is found on the next visit)
    DisposableEffect(id) { onDispose { DataClient.pillForget(id) } }
    val word = DataClient.commandOf(draft)
    fun put(t: String) = DataClient.setField(id, TextFieldValue(t, TextRange(t.length)), typed = false)
    var menu by remember { mutableStateOf(false) }; var models by remember { mutableStateOf(false) }; var finding by remember(id) { mutableStateOf(false) }
    val rowsNow by rememberUpdatedState(rows); var found by remember(id) { mutableStateOf("") } // the row find or a search hit went to, marked
    var order by remember(id) { mutableStateOf<DataClient.Order?>(null) }; var cancellingOrder by remember(id) { mutableStateOf(false) }
    LaunchedEffect(id, list.size, thread?.state, DataClient.conn) { if (DataClient.has("order")) runCatching { DataClient.order(id) }.onSuccess { order = it } }
    // the review bar (#1305): asked again when the thread's entries or turn change (a review starts with a turn; a press anywhere logs a line)
    var review by remember(id) { mutableStateOf<DReviewBar?>(null) }; var reviewing by remember(id) { mutableStateOf(false) }
    LaunchedEffect(id, list.size, thread?.state, DataClient.conn) { if (DataClient.has("reviewmode")) runCatching { DataClient.review(id) }.onSuccess { review = it } }
    LaunchedEffect(id, all.size, thread?.state, DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE && !DataClient.has("open")) runCatching { DataClient.loadQueue(id) } }
    // Buy it: the hub's button for this thread (bundled in thread.open when `open` feature is present; fetched separately only on older hubs)
    var buy by remember(id) { mutableStateOf<DataClient.Buy?>(DataClient.threadBuys[id]) }; var buying by remember(id) { mutableStateOf(false) }
    LaunchedEffect(id, DataClient.threadBuys[id]) { DataClient.threadBuys[id]?.let { buy = it } }
    LaunchedEffect(id, thread?.state, DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE && !DataClient.has("open") && thread?.state != "working") runCatching { DataClient.buyOf(id) }.onSuccess { buy = it } }
    val startBuy: () -> Unit = { if (!buying) { buying = true; scope.launch { try { val t = DataClient.buy(id); if (t.isNotEmpty()) go(t) } catch (e: Exception) { notice = e.message ?: Msg.android_buy_failed } finally { buying = false } } } }
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    // Choose a file (a datasheet, a CSV): sent to the hub at once, as the desktop's paperclip does; a chip with its name until the message goes
    val pendingFiles = remember(id) { DataClient.pendingFiles(id) }
    var uploading by remember(id) { mutableStateOf("") }
    val pickFile = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            val job = scope.launch { uploading = uri.lastPathSegment?.substringAfterLast('/').orEmpty().ifEmpty { "…" }; notice = ""
                try { pendingFiles.add(DataClient.attachFile(ctx, id, uri)) } catch (e: Exception) { notice = e.message ?: Msg.upload_failed } finally { uploading = "" } }
            DataClient.trackUpload(id, job)
        }
    }
    fun uploadVideos(uris: List<android.net.Uri>, cleanupFiles: Boolean = false) {
        val job = scope.launch {
            for (u in uris) {
                uploading = u.lastPathSegment?.substringAfterLast('/').orEmpty().ifEmpty { "video" }; notice = ""
                try { pendingFiles.add(DataClient.attachFile(ctx, id, u)) } catch (e: Exception) { notice = e.message ?: Msg.upload_failed } finally { uploading = "" }
                if (cleanupFiles && u.scheme == "file") runCatching { java.io.File(u.path.orEmpty()).delete() }
            }
        }
        DataClient.trackUpload(id, job)
    }
    val early = DataClient.has("attachPictures")
    LaunchedEffect(id, early, pending.toList()) { DataClient.picturesOfDraft(id, pending.toList()) }
    LaunchedEffect(id, DataClient.incomingImages.size) {
        if (DataClient.incomingImages.isNotEmpty()) {
            val imgs = DataClient.incomingImages.toList()
            DataClient.incomingImages.clear()
            for (b in imgs) { if (pending.size < 4) pending.add(b) }
        }
    }
    LaunchedEffect(id, DataClient.incomingVideos.size) {
        if (DataClient.incomingVideos.isNotEmpty()) {
            val vids = DataClient.incomingVideos.toList()
            DataClient.incomingVideos.clear()
            uploadVideos(vids, cleanupFiles = true)
        }
    }
    var usageOpen by remember(id) { mutableStateOf(false) }
    thread?.let { t ->
        ThreadMenus(
            t,
            menu,
            { menu = false },
            { back() },
            if (DataClient.has("search")) ({ finding = true }) else null,
            buy?.label?.let { it to startBuy },
            opened = { go(it) },
            onUsage = { usageOpen = true },
        )
        if (models) PickerSheet(t.id, DNewThreadChoice(), {}) { models = false }
    }
    if (usageOpen) {
        UsageSheetDialog(
            thread = id,
            memory = thread?.memory,
            close = { usageOpen = false },
            onSwitchModel = { usageOpen = false; models = true },
            onCompact = { usageOpen = false; scope.launch { runCatching { DataClient.send(id, "/compact") } } },
        )
    }
    // go to a message (a find match, a home search hit): its row, loading earlier pages until it is there; marked until the next one or the find bar closes
    var jumping by remember(id) { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    fun jump(msg: String, fade: Boolean) { jumping?.cancel(); jumping = scope.launch {
        var n = 0
        while (n++ < 30) {
            val now = rowsNow; val at = now.indexOfFirst { r -> r is DRow.Entry && (r.entry.id == msg) || r is DRow.Fold && r.fold.items.any { it.id == msg } }
            if (at >= 0) { stick = false; state.scrollToItem(at); found = now[at].id; if (fade) { kotlinx.coroutines.delay(2500); if (found == now[at].id) found = "" }; break }
            if (DataClient.older[id] == null) { notice = Msg.android_message_gone; break }
            // looking for it is asking: once past an earlier failure, and no further than the next (its Retry shows)
            if (n > 1 && id in DataClient.olderFailed) break
            DataClient.loadOlder(id, retry = n == 1); kotlinx.coroutines.delay(400)
        }
    } }
    // Use the approval ID, even when a relay/legacy hub chose a different entry ID.
    // A cold launch may first paint a stale cache with the same number of rows.
    val requestedAsk = DataClient.pendingAsk
    val requestedRow = if (requestedAsk.isEmpty()) null else rows.firstOrNull {
        it is DRow.Entry && (it.entry.ask?.id == requestedAsk || it.id == "ask:$requestedAsk")
    }
    LaunchedEffect(id, requestedRow?.id, DataClient.pushNavSeq) {
        if (requestedRow != null && DataClient.pendingAsk == requestedAsk) {
            DataClient.pendingAsk = ""
            jump(requestedRow.id, true)
        }
    }
    // a message hit tapped on the home search: once the thread's first page is here
    LaunchedEffect(id, DataClient.pendingMsg, all.isNotEmpty()) { val m = DataClient.pendingMsg; if (m.isNotEmpty() && all.isNotEmpty()) { DataClient.pendingMsg = ""; jump(m, false) } }
    if (finding && !DataClient.has("find")) FindInThread(id, { finding = false }) { msg -> jump(msg, true) }
    val projTarget = thread?.let { t ->
        projectBreadcrumbTarget(
            projectId = t.project,
            history = t.history,
            projects = DataClient.projects,
            sections = DataClient.sections,
            hasSections = DataClient.has("sections"),
        )
    }
    // a bot's own thread: its bot's name leads back to its chat
    val ofBot = thread?.bot?.takeIf { it.isNotEmpty() }?.let { o -> DataClient.bots.firstOrNull { it.id == o && it.thread.isNotEmpty() } }
    var runningCommand by remember(id) { mutableStateOf(false) }
    fun runCommand() {
        if (runningCommand || uploading.isNotEmpty() || DataClient.hasActiveUploads(id)) return
        if ((pending.isNotEmpty() || pendingFiles.isNotEmpty()) && !DataClient.takesFiles(word)) {
            notice = Msg.composer_command_attachments
            return
        }
        runningCommand = true
        notice = ""; existing = null
        fun replaceCommand(next: String) { if (DataClient.field(id).text == draft) put(next) }
        val images = pending.toList(); val files = pendingFiles.toList()
        scope.launch { try {
            val r = DataClient.runCommand(id, draft.trim(), images, files)
            when (r.optString("kind")) {
                "edit" -> replaceCommand(r.optString("text"))
                "secret" -> { box = r.optString("name"); replaceCommand("") }
                "intent" -> { notice = Msg.intent_saved; replaceCommand("") }
                // /project: alone, the Add project screen; made, its first thread opens; a folder that holds something, Add existing under the reason
                "project" -> { replaceCommand(""); DataClient.openAddProject = true }
                // /project <repository address> [message]: Add project's Clone from git on it, the message kept for its first thread
                "clone" -> { replaceCommand(""); Clones.ask = CloneAsk(r.optString("repo"), r.optString("text")) }
                "made" -> {
                    replaceCommand("")
                    pending.removeAll { p -> images.any { it === p } }; pendingFiles.removeAll(files)
                    notice = r.optString("note")
                    r.optString("thread").takeIf { it.isNotEmpty() }?.let { thread ->
                        val prompt = r.optString("unsent")
                        if (prompt.isNotEmpty()) DataClient.setField(thread, TextFieldValue(prompt, TextRange(prompt.length)), typed = false)
                        if (r.has("unsent")) DataClient.restorePendingAttachments(thread, images, files)
                        DataClient.linkTarget = LinkTarget(LinkTarget.Kind.THREAD, thread)
                    }
                }
                "exists" -> { notice = r.optString("error"); existing = r.optString("path") to draft }
                else -> replaceCommand("")
            }
        } catch (e: Exception) { notice = e.message ?: Msg.android_failed_generic } finally { runningCommand = false } }
    }
    // the last answer stays up, not picked from, until the one for this text replaces it: the menu never goes away and comes back at each key
    var commandAnswer by remember(id) { mutableStateOf<Pair<TextFieldValue, CommandMenu>?>(null) }
    var selectedCommand by remember(id) { mutableIntStateOf(0) }
    val slash = field.text.trimStart().startsWith("/") && field.selection.collapsed
    LaunchedEffect(id, field, slash) {
        val menu = if (slash) runCatching { CommandMenu.load(id, field) }.getOrNull() else null
        ensureActive() // runCatching also catches the cancel of a newer key
        if (menu?.items != commandAnswer?.second?.items) selectedCommand = 0
        commandAnswer = menu?.let { field to it }
    }
    val commandMenu = commandAnswer?.second?.takeIf { slash }
    fun pickCommand(index: Int) {
        if (commandAnswer?.first == field) commandMenu?.pick(field.text, index)?.let { DataClient.setField(id, it, typed = false) }
    }
    val chrome = CompactChrome.of(androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp, imeUp)
    var hintsDismissed by remember(id, field.text, field.selection) { mutableStateOf(false) }
    var imeWasUp by remember(id) { mutableStateOf(imeUp) }
    LaunchedEffect(imeUp, chrome.compactHeight) {
        if (imeWasUp && !imeUp && !chrome.compactHeight) hintsDismissed = true
        imeWasUp = imeUp
    }
    val predicted = thread?.suggest ?: ""
    val turnRuns = thread?.state == "working"
    LaunchedEffect(id, predicted, turnRuns) { DataClient.suggestAway = DataClient.suggestAway.heard(id, predicted, turnRuns) }
    // (offline, the kept row may be about a turn another device has gone past)
    val suggestion = if (DataClient.conn == DataClient.Conn.ONLINE) DataClient.suggestAway.offer(id, predicted, draft, turnRuns) else ""
    val showCommandMenu = !hintsDismissed && chrome.showSecondaryComposerChrome
    val showSuggestion = suggestion.isNotEmpty() && chrome.showSecondaryComposerChrome
    val commandKeys = Modifier.onPreviewKeyEvent { event ->
        val count = if (showCommandMenu) commandMenu?.items?.size ?: 0 else 0
        if (event.type != KeyEventType.KeyDown || field.composition != null) false
        else if (count == 0 && showSuggestion && event.key == Key.Escape) {
            DataClient.suggestAway = DataClient.suggestAway.put(id, predicted)
            true
        } else if (count == 0 && showSuggestion && event.key == Key.Tab && !event.isShiftPressed && !event.isCtrlPressed && !event.isAltPressed && !event.isMetaPressed) {
            put(suggestion)
            true
        } else if (!showCommandMenu) false
        else if (event.key == Key.Escape && (commandMenu != null || mentionToken(field) != null)) {
            hintsDismissed = true
            true
        } else if (event.isShiftPressed) false
        else if (count == 0 && word != null && event.key == Key.Enter) {
            runCommand()
            true
        } else if (count == 0) false
        else when (event.key) {
            Key.Tab, Key.Enter -> { pickCommand(selectedCommand); true }
            Key.DirectionDown -> { selectedCommand = (selectedCommand + 1) % count; true }
            Key.DirectionUp -> { selectedCommand = (selectedCommand + count - 1) % count; true }
            else -> false
        }
    }
    val photoTools = rememberPhotoTools(pending, { notice = it }, "thread", onVideos = { uploadVideos(it) }, trackJob = { DataClient.trackUpload(id, it) })
    val asked = DataClient.secretAsks[id]?.firstOrNull()
    var dismissedAsk by remember(id, asked?.name) { mutableStateOf(false) }
    val secretDialogOpen = chrome.modalSecretEditor && (box != null || (asked != null && !dismissedAsk))
    if (secretDialogOpen) {
        // Keyed on compactHeight (never imeUp) so tapping the secret input on landscape never unmounts SecretBox or discards its value.
        // Back, outside dismissal, and Cancel locally dismiss an agent request without blocking the thread; a reopen strip remains in the thread body.
        val closeSecret = {
            box = null
            if (asked != null) dismissedAsk = true
        }
        androidx.compose.ui.window.Dialog(onDismissRequest = closeSecret) {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
                SecretBox(id, box ?: asked?.name ?: "", asked?.takeIf { box == null || it.name == box }, closeSecret)
            }
        }
    }
    val voiceAsk = if (dictate) DataVoice.views[id]?.optJSONObject("ask") else null
    val voiceFixing = voiceAsk != null && voiceAsk.optBoolean("fixing") && voiceAsk.optJSONObject("field") != null
    val voiceAskKey = voiceAsk?.optString("text") ?: ""
    var dismissedVoiceFix by remember(id, voiceAskKey, voiceFixing) { mutableStateOf(false) }
    val voiceFixDialogOpen = chrome.modalSecretEditor && voiceFixing && !dismissedVoiceFix
    if (voiceFixDialogOpen) {
        // Give active voice spelling correction its own scrollable surface on short landscape so tapping its input keeps focus and never displaces Send.
        androidx.compose.ui.window.Dialog(onDismissRequest = { dismissedVoiceFix = true }) {
            Column(Modifier.fillMaxWidth().clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.primary), dShapeCard).padding(12.dp).verticalScroll(rememberScrollState())) {
                VoiceStrip(id)
            }
        }
    }
    val replyBox = remember { androidx.compose.ui.focus.FocusRequester() }
    val replyAt = DataClient.replyFocus; LaunchedEffect(replyAt) { if (replyAt > 0 && id in DataClient.replying) runCatching { replyBox.requestFocus() } }
    val planMode = effectivePlanMode(thread)
    val planActive = planMode?.isActive == true
    val planTint = planModeTint(planMode)
    val planPrimary = planMode?.phase in setOf("armed", "planning", "pending")
    var planMenu by remember { mutableStateOf(false) }
    val findActive = finding && DataClient.has("find")
    Column(Modifier.fillMaxSize()) {
        DBar(
            thread?.title ?: "",
            back,
            subtitle = if (chrome.tightIme) null else ofBot?.name ?: projTarget?.title,
            onSubtitleClick = ofBot?.let { b -> { go(b.thread) } } ?: projTarget?.let { target -> { openProject(target.toSecRow()) } },
            subtitleTag = "thread.project",
            showDivider = chrome.showBarDivider,
        ) {
            // Buy it when there is something to buy; the thread's menu; the viewers in the corner (the person's order, 11-04)
            ChatTermButton(chatTerm)
            buy?.let { b -> IconButton(onClick = startBuy, enabled = !buying, modifier = Modifier.testTag("thread.buy")) { Icon(Icons.Default.ShoppingCart, Tr.t(b.label), tint = dcs.primary) } }
            thread?.let { SandboxBadge(it.id, it.status) }
            if (thread != null && DataClient.has("actions")) IconButton(onClick = { menu = true }, modifier = Modifier.testTag("thread.more")) { Icon(Icons.Default.MoreVert, Msg.native_thread_menu, tint = dcs.onSurfaceVariant) }
            if (thread != null && DataClient.has("viewers")) IconButton(onClick = viewer, modifier = Modifier.testTag("thread.viewer")) { Icon(Icons.Default.Dashboard, Msg.thread_viewer, tint = dcs.onSurfaceVariant) }
        }
        // Keep FindBar outside the weighted area so its auto-focused input stays visible above the keyboard on 360 dp landscape.
        if (findActive) FindBar(id, { finding = false; jumping?.cancel(); found = "" }) { if (it.isEmpty()) { jumping?.cancel(); found = "" } else jump(it, false) }
        // Reserve height for DBar and the active input (FindBar or composer) first: everything optional sits in this weighted Column so panels, footers, voice strips, and previews can never displace Send.
        Column(Modifier.weight(1f).fillMaxWidth()) {
            // Defer optional prompts on short landscape viewports and while typing so the composer stays reachable; fold the state strip and usage meter while the keyboard is up.
            ConnBanner(hub, settings, showOffers = chrome.showOffers)
            if (!chrome.compactIme) thread?.let { StateStrip(it, hub) }
            thread?.mark?.let { m -> DMono(Msg.android_machine_on(m.name) + if (m.away) " · " + Msg.android_away else "", dfaint, 11, Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 3.dp).testTag("thread.machine")) }
            if (!chrome.compactIme) {
                DataClient.work[id]?.takeIf { it.rows.isNotEmpty() }?.let { WorkPanel(id, it) }
                if (DataClient.has("tasks")) DataClient.bots.firstOrNull { it.thread == id }?.let { bot ->
                    key(DataClient.usingKey, bot.id) { BotTasksPanel(bot.id, thread?.state) }
                }
                if (thread != null && DataClient.has("browser")) BrowserEntry(thread, openBrowser)
                PushBar(id, all)
            }
            // Keep a pending question near the composer when the conversation is shorter than the pane.
            val openQuestion = list.lastOrNull()?.ask?.let { it.open && it.kind == "input" } == true
            Box(Modifier.weight(1f).fillMaxWidth()) {
                LazyColumn(Modifier.fillMaxSize().keepsEnd(state, { stick }, { itemCount }).testTag("thread.list"), state = state,
                    contentPadding = PaddingValues(vertical = 8.dp),
                    verticalArrangement = if (openQuestion) Arrangement.Bottom else Arrangement.Top) {
                    items(rows.size, key = { rowKeys[it] }, contentType = { rows[it] is DRow.Fold }) { i ->
                        val r = rows[i]
                        Box(Modifier.background(if (found == r.id) dcs.primary.copy(alpha = .16f) else Color.Transparent)) {
                            // Reset a deep offset in the shrinking lazy item on its next
                            // measure. Leave a header already on screen where it is.
                            val reveal: (Int) -> Unit = { offset ->
                                val first = state.firstVisibleItemIndex
                                if (state.layoutInfo.visibleItemsInfo.any { it.index == first && it.key == rowKeys[i] } &&
                                    state.firstVisibleItemScrollOffset > offset) {
                                    state.requestScrollToItem(first, offset)
                                }
                            }
                            when (r) {
                                is DRow.Entry -> EntryRow(id, r.entry, reveal = reveal, goTo = { jump(it, true) }, reply = { DataClient.startReply(id, it) })
                                is DRow.Fold -> FoldRow(id, r.fold, openRuns, reveal) { key -> openRuns = DataFold.toggle(openRuns, key); splitRuns = splitRuns + key }
                            }
                        }
                    }
                    items(paras.size, key = { "para:" + paras[it].id }, contentType = { "para" }) { ParaRow(id, paras[it]) }
                    if (list.isEmpty() && paras.isEmpty() && DataClient.listsLoaded) item("empty") { DMono(Msg.android_thread_empty, dcs.onSurfaceVariant, 13, Modifier.padding(14.dp)) }
                    if (thread?.state == "working") item("working") { WorkingRow() }
                }
                OlderNotice(id, Modifier.align(Alignment.TopCenter))
            }
            if (!chrome.compactIme) ChatFooter(id, state, list, "thread", follow) { it.id }
            // No meter has a row: with the keyboard away the context fills this line. The words are in the menu's Usage & Models.
            if (!chrome.tightIme) Box {
                DLine()
                thread?.ctxPct?.takeIf { it >= 0 && !imeUp }?.let { pct ->
                    val tone = if (pct >= 85) dcs.error else if (pct >= 60 || thread.memory?.state == "held") dwarn else dcs.primary
                    Box(Modifier.fillMaxWidth(pct.coerceIn(0, 100) / 100f).height(1.dp).background(tone).testTag("thread.ctx"))
                }
            }
            if (chrome.showSecondaryComposerChrome) {
                if (!id.contains('~')) NoProviderBanner { DataClient.openAccounts = true }
                review?.let { r -> ReviewBar(r, !reviewing) { if (!reviewing) { reviewing = true; scope.launch { try { review = DataClient.reviewSet(id, r.value) } catch (e: Exception) { notice = e.message ?: "" } finally { reviewing = false } } } } }
                order?.let { o -> OrderCard(id, o, cancellingOrder, onRequote = { DataClient.send(id, it) }, onCancel = {
                    if (!cancellingOrder) {
                        cancellingOrder = true
                        scope.launch { try { DataClient.cancelOrder(id); order = null } catch (e: Exception) { notice = e.message ?: "" } finally { cancellingOrder = false } }
                    }
                }) }
                if (showCommandMenu) commandMenu?.let { CommandBar(it, selectedCommand) { i -> pickCommand(i) } }
                if (showCommandMenu && commandMenu?.mentions != false) MentionPopup(field, id) { DataClient.setField(id, it, typed = false) }
                DataClient.btw[id]?.let { b -> BtwCard(b) { DataClient.closeBtw(id) } }
                if (queue.isNotEmpty()) {
                    // A remote send may label the recipient with the machine's name. The bot directory identifies the bot by this exact thread.
                    val recipient = DataClient.bots.firstOrNull { it.thread == id }?.name
                    QueueStrip(id, queue, recipient)
                }
            }
            if ((box != null || asked != null) && !chrome.modalSecretEditor) {
                SecretBox(id, box ?: asked?.name ?: "", asked?.takeIf { box == null || it.name == box }, { box = null })
            }
            if (chrome.showSecondaryComposerChrome) {
                if (chrome.modalSecretEditor && asked != null && dismissedAsk && box == null) {
                    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        DMono(Msg.android_secret_named(asked.name), dcs.onSurface, 12, Modifier.weight(1f), lines = 1)
                        DBtn(Msg.android_open, true, true, Modifier.testTag("thread.secret.reopen"), small = true) { dismissedAsk = false }
                    }
                }
                val hasSecondary = notice.isNotEmpty() || existing != null || thread?.mark != null ||
                    DataClient.sendError[id] != null || (!DataClient.streamer && LocalEditorNotices.current.currentSnackbarData != null) ||
                    pending.isNotEmpty() || pendingFiles.isNotEmpty() || uploading.isNotEmpty() ||
                    (dictate && !voiceFixDialogOpen) ||
                    DataClient.replying[id] != null || (planMode != null && planActive) || showSuggestion
                if (hasSecondary) {
                    Column(Modifier.fillMaxWidth().padding(start = 12.dp, top = 8.dp, end = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (notice.isNotEmpty()) DMono(Tr.t(notice), dwarn, 12)
                        existing?.let { (dir, original) -> DBtn(Msg.android_hub_cmd_project_existing, false, true, Modifier.testTag("thread.project.existing")) { scope.launch { try { DataClient.addProject(dir); existing = null; notice = ""; if (DataClient.field(id).text == original) put("") } catch (e: Exception) { notice = e.message ?: Msg.android_failed_generic } } } }
                        thread?.mark?.let { m -> DMono(SidebarText.machineLine(m.runs) + if (m.away) " · " + Msg.android_away else "", dfaint, 11, Modifier.testTag("thread.runs")) }
                        DataClient.sendError[id]?.let {
                            DMono(Tr.t(it), dcs.error, 12, Modifier.testTag("thread.refused"))
                            if (DNoProvider.isSendError(it)) DBtn(Msg.provider_notice_button, false, true, Modifier.testTag("thread.refused.accounts")) { DataClient.openAccounts = true }
                        }
                        val messages = LocalEditorNotices.current
                        if (!DataClient.streamer && messages.currentSnackbarData != null) SnackbarHost(messages)
                        PendingPics(pending, "thread")
                        if (pendingFiles.isNotEmpty() || uploading.isNotEmpty()) Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                            pendingFiles.toList().forEach { f ->
                                if (VideoMedia.isVideoName(f.name)) VideoChip(f, Modifier.testTag("thread.pending.video")) { pendingFiles.remove(f) }
                                else FileChip(f.name, Modifier.testTag("thread.pending.file")) { pendingFiles.remove(f) }
                            }
                            if (uploading.isNotEmpty()) DMono(Msg.gpui_attach_uploading(uploading), dfaint, 12, Modifier.testTag("thread.pending.uploading"))
                        }
                        if (dictate && chrome.modalSecretEditor && voiceFixing && dismissedVoiceFix) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                DMono(Tr.t(voiceAskKey), dcs.onSurfaceVariant, 12, Modifier.weight(1f), lines = 1)
                                DBtn(Msg.android_open, true, true, Modifier.testTag("voice.fix.reopen"), small = true) { dismissedVoiceFix = false }
                            }
                        } else if (dictate && !voiceFixDialogOpen) VoiceStrip(id)
                        // Reply on a message: the strip over the box (who wrote it, its first line; a tap goes to it, × drops it), and the box takes the keyboard
                        DataClient.replying[id]?.let { r -> ReplyStrip(r, go = { jump(r.id, true) }) { DataClient.dropReply(id) } }
                        if (planMode != null && planActive) {
                            Row(
                                Modifier.fillMaxWidth().clip(dShape).background(dcs.surfaceVariant).border(BorderStroke(1.dp, planTint.copy(alpha = 0.45f)), dShape).padding(horizontal = 8.dp, vertical = 5.dp).testTag("thread.plan.banner"),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(Modifier.width(2.dp).height(14.dp).background(planTint))
                                DMono(planBannerText(planMode), planTint, 10, Modifier.weight(1f), lines = 2)
                                if (planMode.phase == "armed" || planMode.phase == "planning") {
                                    val isOnce = planMode.scope == "once"
                                    DMono(
                                        if (isOnce) Msg.gpui_planmode_scope_always else Msg.gpui_planmode_scope_once,
                                        planTint,
                                        10,
                                        Modifier.clip(dShape).border(BorderStroke(1.dp, planTint.copy(alpha = 0.6f)), dShape).clickable {
                                            scope.launch { runCatching { DataClient.setPlanMode(id, if (isOnce) PlanModeTarget.ALWAYS else PlanModeTarget.ONCE) } }
                                        }.padding(horizontal = 6.dp, vertical = 2.dp),
                                        bold = true,
                                    )
                                    DMono(
                                        Msg.settings_lang_off,
                                        dcs.onSurfaceVariant,
                                        10,
                                        Modifier.clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).clickable {
                                            scope.launch { runCatching { DataClient.setPlanMode(id, PlanModeTarget.OFF) } }
                                        }.padding(horizontal = 6.dp, vertical = 2.dp),
                                    )
                                }
                            }
                        }
                        if (showSuggestion) SuggestStrip(suggestion, take = { put(suggestion); runCatching { replyBox.requestFocus() } }) { DataClient.suggestAway = DataClient.suggestAway.put(id, predicted) }
                    }
                }
            }
        }
        if (!(findActive && chrome.compactIme)) {
            Column(
                Modifier.fillMaxWidth().padding(
                    horizontal = 12.dp,
                    vertical = if (chrome.tightIme) 0.dp else if (chrome.compactIme) 4.dp else 8.dp,
                ),
                verticalArrangement = Arrangement.spacedBy(if (chrome.compactIme) 4.dp else 8.dp),
            ) {
                val blank = draft.isBlank() && pending.isEmpty() && pendingFiles.isEmpty()
            val sendOrStop: @Composable (Modifier) -> Unit = { btnMod ->
                if (running && blank) DBtn(Msg.composer_stop, false, modifier = btnMod.testTag("thread.stop"), danger = true) { DataClient.interrupt(id) }
                else DBtn(word?.label?.let(Tr::t) ?: (if (planPrimary) Msg.gpui_mgmt_plan_tab else Msg.composer_send), true, !blank && uploading.isEmpty() && !DataClient.hasActiveUploads(id), btnMod.testTag("thread.send")) {
                    notice = ""; existing = null
                    // sent: the keyboard goes away, so the reply has the screen (a tap on the box brings it back)
                    // (focus first: the keyboard's word in progress is committed before the box empties, never after it)
                    if (word == null) {
                        val text = draft; focus.clearFocus()
                        val (imgs, files) = DataClient.takePendingAttachments(id)
                        val hasAtt = imgs.isNotEmpty() || files.isNotEmpty()
                        val spoken = if (dictate) DataVoice.dictated(id)?.takeIf { VoiceText.shouldMarkVoice(text, hasAtt, DataClient.has("voiceAttachments")) } else null
                        if (dictate) DataVoice.sent(id)
                        DataClient.suggestAway = DataClient.suggestAway.sent(id, predicted)
                        // Other sends (Compact, Requote, delayed dictation) do not own this field.
                        if (DataClient.send(id, text, imgs, voice = spoken, reply = DataClient.replying[id], files = files).isNotEmpty()) {
                            DataClient.dropReply(id)
                            if (DataClient.field(id).text == text) put("")
                        }
                        stick = true
                    }
                    else runCommand()
                }
            }
            // Keep ComposerField at one composition site across IME transitions so focus never drops when compact landscape inlines Send/Stop.
            // Focusing the composer closes FindBar so reopening the keyboard never unmounts the newly focused composer.
            val voiceView = if (dictate) DataVoice.views[id] else null
            val voiceCounting = dictate && DataVoice.countdown == id
            val voicePending = if (dictate) DataVoice.pending?.takeIf { it.tid == id } else null
            val voiceRecording = dictate && voiceView?.optBoolean("on") == true
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                ComposerField(
                    id,
                    field,
                    { DataClient.setField(id, it) },
                    if (id.contains('~')) Msg.native_bot_message else Msg.android_composer_hint,
                    Modifier.weight(1f).then(commandKeys).focusRequester(replyBox).onFocusChanged {
                        if (it.isFocused && finding) { finding = false; jumping?.cancel(); found = "" }
                    }.testTag("thread.composer"),
                    chrome.threadComposerMaxLines,
                    if (planActive) planTint else dcs.primary,
                )
                if (chrome.inlineComposer) {
                    if (voiceCounting) {
                        DBtn(Msg.voice_eot_hold, true, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).height(48.dp).testTag("voice.hold")) { DataVoice.hold() }
                    } else if (voicePending != null) {
                        DBtn(Msg.voice_cmd_undo, true, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).height(48.dp).testTag("voice.undo")) { DataVoice.undo() }
                    }
                    if (voiceRecording) {
                        val stopLabel = voiceView?.optString("stop")?.takeIf { it.isNotEmpty() }?.let(Tr::t) ?: Msg.composer_stop
                        DBtn(stopLabel, false, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).height(48.dp).testTag("voice.stop"), danger = true) { DataVoice.stop(id) }
                    }
                    sendOrStop(Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).height(48.dp))
                }
            }
            if (!chrome.inlineComposer) {
                Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (thread != null && (DataClient.has("picker") || thread.chip.isNotEmpty())) ModelChip(thread.chip.ifEmpty { "${thread.provider} / ${thread.model.ifEmpty { Msg.common_default }}" }, "thread.model", Modifier.weight(1f), provider = thread.provider, resetAt = thread.chipResetAt, favorites = rememberFavoriteMenu(id, { models = true }, { notice = it })) { models = true } else Spacer(Modifier.weight(1f))
                    if (DataClient.has("plan") && planMode != null) {
                        val pcol = if (planActive) planTint else dcs.onSurfaceVariant
                        Box(
                            Modifier.height(40.dp).clip(dShape).background(dcs.surfaceVariant).border(BorderStroke(1.dp, if (planActive) planTint else dcs.outlineVariant), dShape)
                                .combinedClickable(
                                    onClick = {
                                        val nxt = nextPlanModeCycle(planMode)
                                        scope.launch { runCatching { DataClient.setPlanMode(id, nxt) } }
                                    },
                                    onLongClick = { planMenu = true },
                                )
                                .padding(horizontal = 8.dp).testTag("thread.plan.toggle"),
                            contentAlignment = Alignment.Center,
                        ) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                Icon(Icons.Default.Checklist, Msg.gpui_planmode_tip, tint = pcol, modifier = Modifier.size(16.dp))
                                DMono(if (planActive) planPhaseLabel(planMode) else Msg.gpui_mgmt_plan_tab, pcol, 10, bold = planActive)
                            }
                            DropdownMenu(planMenu, { planMenu = false }) {
                                DropdownMenuItem({ Text(Msg.settings_lang_off, fontFamily = BpUi) }, { planMenu = false; scope.launch { runCatching { DataClient.setPlanMode(id, PlanModeTarget.OFF) } } })
                                DropdownMenuItem({ Text(Msg.gpui_planmode_scope_once, fontFamily = BpUi) }, { planMenu = false; scope.launch { runCatching { DataClient.setPlanMode(id, PlanModeTarget.ONCE) } } })
                                DropdownMenuItem({ Text(Msg.gpui_planmode_scope_always, fontFamily = BpUi) }, { planMenu = false; scope.launch { runCatching { DataClient.setPlanMode(id, PlanModeTarget.ALWAYS) } } })
                            }
                        }
                    }
                    PhotoToolsButtons(photoTools) { close -> DropdownMenuItem({ Text(Msg.android_attach_file, fontFamily = BpUi) }, { close(); pickFile.launch(arrayOf("*/*")) }, Modifier.testTag("thread.attach.file"), leadingIcon = { Icon(Icons.Default.Description, null) }) }
                    if (dictate && (DataVoice.always || DataVoice.alwaysWanted)) AlwaysPill()
                    if (dictate) MicChip(DataVoice.on(id), held = { begins -> DataVoice.held(id, begins) { if (androidx.core.content.ContextCompat.checkSelfPermission(ctx, android.Manifest.permission.RECORD_AUDIO) == android.content.pm.PackageManager.PERMISSION_GRANTED) DataVoice.press(id) else micAsk.launch(android.Manifest.permission.RECORD_AUDIO) } }) {
                        if (DataVoice.on(id) || androidx.core.content.ContextCompat.checkSelfPermission(ctx, android.Manifest.permission.RECORD_AUDIO) == android.content.pm.PackageManager.PERMISSION_GRANTED) DataVoice.press(id)
                        else micAsk.launch(android.Manifest.permission.RECORD_AUDIO)
                    }
                    sendOrStop(Modifier.height(40.dp))
                }
            }
            }
        }
    }
}

@Composable
private fun FoldCollapse(target: String, close: () -> Unit) {
    Row(Modifier.heightIn(min = 40.dp).clickable(onClick = close).padding(horizontal = 8.dp)
        .testTag("collapse.$target"), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Default.ExpandLess, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(15.dp))
        Spacer(Modifier.width(8.dp))
        DMono(Msg.gpui_c_term_collapse, dcs.onSurfaceVariant, 12)
    }
}

/** A run of tool calls as one line (the desktop's fold row): a tap opens it, each call a line of its own. */
@Composable
private fun FoldRow(tid: String, f: DFold, openRuns: Set<String>, reveal: (Int) -> Unit, toggle: (String) -> Unit) {
    val open = f.id in openRuns
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 3.dp)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 36.dp).clip(dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).clickable { toggle(f.id) }.padding(horizontal = 8.dp).testTag("fold.${f.id}"), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, if (open) Msg.common_hide else Msg.common_show, tint = dcs.onSurfaceVariant, modifier = Modifier.size(15.dp)); Spacer(Modifier.width(8.dp))
            DMono(Tr.t(f.label), dcs.onSurfaceVariant, 12)
        }
        if (open) {
            f.items.forEach { e ->
                key(e.id) {
                    var offset by remember { mutableIntStateOf(0) }
                    Box(Modifier.onGloballyPositioned { offset = it.positionInParent().y.toInt() }) {
                        if (DataFold.isThought(e)) {
                            val key = "thought:${e.id}"
                            ThoughtRow(tid, e, key in openRuns, { reveal(offset) }) { toggle(key) }
                        } else ToolRow(e) { reveal(offset) }
                    }
                }
            }
            if (DataFold.needsCollapse(f.items)) FoldCollapse("fold:${f.id}") { toggle(f.id); reveal(0) }
        }
    }
}

private fun threadAllowsRelativePaths(tid: String): Boolean {
    val p = DataClient.threads.firstOrNull { it.id == tid }?.project.orEmpty()
    return p.isNotEmpty() && p != "_chats" && p != "scratch" && !p.startsWith("_")
}

/** A thought the agent sent (data/1 `folds`, #1325): shut, its first line beside a chevron, as Settings' Show thinking says ("folded"); a tap opens the
 *  whole of it as Markdown and shuts it again. The desktop's screens/thought.rs. */
@Composable
private fun ThoughtRow(tid: String, e: DEntry, open: Boolean, reveal: () -> Unit, toggle: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 2.dp).testTag("thought.${e.id}")) {
        Row(Modifier.fillMaxWidth().heightIn(min = 32.dp).clickable(onClick = toggle).testTag("thought.head.${e.id}"), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, if (open) Msg.common_hide else Msg.common_show, tint = dfaint, modifier = Modifier.size(14.dp)); Spacer(Modifier.width(6.dp))
            Text(streamed(Tr.t(e.label.ifEmpty { "thinking" })), color = dfaint, fontFamily = BpMono, fontSize = 12.sp, fontWeight = FontWeight.Bold)
            if (!open) { Spacer(Modifier.width(8.dp)); Text(streamed(DataFold.thoughtLine(e.text)), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f)) }
        }
        if (open) Row(Modifier.padding(start = 6.dp, top = 2.dp, bottom = 4.dp).height(IntrinsicSize.Min)) {
            Box(Modifier.width(1.dp).fillMaxHeight().background(dcs.outlineVariant)); Spacer(Modifier.width(10.dp))
            Box(Modifier.alpha(.85f).testTag("thought.body.${e.id}")) { MdText(e.text, thread = tid, links = e.links, copy = CopyLookup.of(e.copy, DataClient.has("copy"), false), allowRelativePaths = threadAllowsRelativePaths(tid)) }
        }
        if (open && DataFold.detailLines(e.text) >= 8) FoldCollapse("thought:${e.id}") { toggle(); reveal() }
    }
}

internal val LocalEditorNotices = staticCompositionLocalOf { SnackbarHostState() }
internal val LocalEditorThread = androidx.compose.runtime.staticCompositionLocalOf { "" }

@Composable
private fun ToolRow(e: DEntry, reveal: () -> Unit) {
    var whole by remember(e.id) { mutableStateOf(false) }
    val step = e.kind == "step"
    val name = if (step) "" else e.tool?.name ?: "tool"
    val what = if (step) Tr.t(e.label.ifEmpty { "Design change" }) else if (e.tool?.summary.isNullOrEmpty()) "" else e.text
    // an Agent call opens its subagent's own view (feature subview); any other call shows all of itself
    val sub = e.tool?.sub.orEmpty().takeIf { it.isNotEmpty() && DataClient.has("subview") }; val openSub = LocalOpenSub.current
    Column {
        Row(Modifier.fillMaxWidth().clickable { if (sub != null) openSub(sub) else whole = !whole }.padding(start = 8.dp, top = 3.dp, bottom = 3.dp).testTag(if (sub != null) "tool.sub.$sub" else "tool.${e.id}"), verticalAlignment = Alignment.CenterVertically) {
            if (name.isNotEmpty()) { Text(streamed(Tr.t(name)), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp, fontWeight = FontWeight.Bold); Spacer(Modifier.width(8.dp)) }
            Text(streamed(what), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, maxLines = if (whole) Int.MAX_VALUE else 3, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            if (LocalEditorThread.current.isNotEmpty() && name.lowercase() in setOf("edit","read","write","read_file","write_file") && what.isNotBlank() && !what.contains('\n')) {
                EditorMenu(LocalEditorThread.current, what, link = true)
            }
            if (sub != null) { Spacer(Modifier.width(8.dp)); DMono(Msg.android_open, dcs.primary, 12); Icon(Icons.Default.ChevronRight, null, tint = dcs.primary, modifier = Modifier.size(14.dp)) }
        }
        if (whole && DataFold.detailLines(what) >= 8) {
            Box(Modifier.padding(start = 14.dp)) { FoldCollapse("tool:${e.id}") { whole = false; reveal() } }
        }
    }
}

/** A reply still being written: a message's Markdown (streamer mode included) in the message's place, with no footer. One list item for the
 *  whole row, so when the message takes over at the same index the reader's place in it stays. */
@Composable
private fun ParaRow(tid: String, p: LivePara) {
    val hubCopy = DataClient.has("copy")
    val copy = remember(hubCopy) { CopyLookup.of(null, hubCopy, true) } // one object: a new one each time would draw every piece again
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp).testTag("thread.para"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        p.pieces.forEachIndexed { i, text ->
            key(i) { MdText(text, thread = tid, copy = copy, allowRelativePaths = threadAllowsRelativePaths(tid)) }
        }
    }
}

/** The working square beside its word, while the turn runs. Its pose is read only where it is drawn: a step draws one frame and composes nothing. */
@Composable
private fun WorkingRow() {
    val owner = androidx.lifecycle.compose.LocalLifecycleOwner.current
    val pose = remember { mutableFloatStateOf(1f) }
    // the steps stop with the app out of sight, and start again (or not, with animations turned off meanwhile) when it is back
    LaunchedEffect(owner) {
        owner.lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.STARTED) {
            while (android.animation.ValueAnimator.areAnimatorsEnabled()) {
                val now = android.os.SystemClock.uptimeMillis()
                pose.floatValue = WorkingSquare.pose(now)
                delay(WorkingSquare.untilNext(now))
            }
            pose.floatValue = 1f
        }
    }
    val color = dok
    Row(Modifier.padding(horizontal = 14.dp, vertical = 8.dp).testTag("thread.working"), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(WorkingSquare.SIDE.dp).drawBehind {
            val d = pose.floatValue; val side = WorkingSquare.size(d).dp.toPx()
            drawRect(color, Offset((size.width - side) / 2, (size.height - side) / 2), Size(side, side), alpha = WorkingSquare.opacity(d))
        })
        Spacer(Modifier.width(8.dp)); DText(Msg.phase_working, dcs.onSurfaceVariant, 14, lines = 1)
    }
}

@Composable
private fun BtwCard(b: DataClient.Btw, close: () -> Unit) {
    Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 8.dp).testTag("thread.btw")) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            DMono(Msg.native_composer_btw(b.q), modifier = Modifier.weight(1f))
            IconButton(onClick = close, modifier = Modifier.testTag("thread.btw.close")) { Icon(Icons.Default.Close, Msg.common_close, tint = dcs.onSurfaceVariant) }
        }
        Text(streamed(b.a), color = dcs.onSurface, fontSize = 13.sp, modifier = Modifier.heightIn(max = 220.dp).verticalScroll(rememberScrollState()))
    }
}

/** The masked box of a chat: `/secret`, or an agent's request. The value is held here and leaves once, as `secret.set`; it is never a draft. */
@Composable
private fun SecretBox(tid: String, name0: String, asked: DataClient.SecretAsk?, shut: () -> Unit) {
    val scope = rememberCoroutineScope()
    var name by remember(tid, name0) { mutableStateOf(name0) }; var value by remember(tid, name0) { mutableStateOf("") }; var err by remember(tid, name0) { mutableStateOf("") }
    Column(Modifier.fillMaxWidth().clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.primary), dShapeCard).padding(12.dp).testTag("thread.secret"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(streamed(if (name0.isEmpty()) Msg.android_secret_new else Msg.android_secret_named(name0)), color = dcs.onSurface, fontSize = 13.sp, modifier = Modifier.weight(1f))
            // an agent's request: × says no to it (its agent goes on without), Cancel only shuts the box
            if (asked != null) DismissX(Msg.android_secret_notneeded, "thread.secret.dismiss") { scope.launch { runCatching { DataClient.dismissSecret(tid, asked.name) }; value = ""; shut() } }
        }
        asked?.purpose?.takeIf { it.isNotEmpty() }?.let { DMono(it) }
        if (name0.isEmpty()) DField(name, { name = it }, Msg.bots_name, Modifier.testTag("thread.secret.name"), mono = true)
        Box(Modifier.fillMaxWidth().clip(dShape).background(dcs.surface).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).padding(12.dp)) {
            if (value.isEmpty()) Text(Msg.android_secret_paste, color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 13.sp)
            BasicTextField(value, { value = it }, textStyle = TextStyle(color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp), cursorBrush = SolidColor(dcs.primary), maxLines = 1,
                visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false), modifier = Modifier.fillMaxWidth().testTag("thread.secret.value"))
        }
        if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 12)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DBtn(Msg.common_save, true, name.isNotBlank() && value.isNotBlank(), Modifier.testTag("thread.secret.save")) { scope.launch { try { DataClient.saveSecret(tid, name.trim(), value, asked?.purpose ?: ""); value = ""; shut() } catch (e: Exception) { err = e.message ?: Msg.android_secret_refused } } }
            DBtn(Msg.common_cancel, false, true, Modifier.testTag("thread.secret.cancel")) { value = ""; shut() }
        }
    }
}

/** Reply's strip over the composer (the desktop's `reply-strip`): who wrote the message and its first line; a tap goes to it, × drops the reply. */
@Composable
private fun ReplyStrip(r: DReplyRef, go: () -> Unit, drop: () -> Unit) {
    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min).clip(dShape).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).testTag("thread.reply.strip"), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.width(2.dp).fillMaxHeight().background(dcs.primary))
        Column(Modifier.weight(1f).clickable(onClick = go).padding(horizontal = 8.dp, vertical = 4.dp)) {
            DMono(if (ReplyDraft.mine(r)) Msg.secret_you else Msg.model_col_agent, dcs.primary, 11, bold = true)
            DMono(Msg.gpui_b_replying_to(ReplyDraft.firstLine(r.text)), dcs.onSurfaceVariant, 11, lines = 1)
        }
        IconButton(onClick = drop, modifier = Modifier.size(36.dp).testTag("thread.reply.drop")) { Icon(Icons.Default.Close, Msg.reply_cancel, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)) }
    }
}

/** The next prompt the thread's agent predicted, over the empty box: a tap puts it in the box and sends nothing, × puts it away. */
@Composable
private fun SuggestStrip(text: String, take: () -> Unit, drop: () -> Unit) {
    Row(Modifier.fillMaxWidth().clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape), verticalAlignment = Alignment.CenterVertically) {
        DText(text, dcs.onSurfaceVariant, 13, Modifier.weight(1f).clickable(onClickLabel = Msg.web_composer_suggest, onClick = take).padding(horizontal = 8.dp, vertical = 10.dp).testTag("thread.suggest"), lines = 2)
        IconButton(onClick = drop, modifier = Modifier.size(40.dp).testTag("thread.suggest.drop")) { Icon(Icons.Default.Close, Msg.approval_dismiss, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)) }
    }
}

/** Reply by a swipe right, as messaging apps do: the message follows the finger, the arrow shows; let go past it (ReplyDraft.swipe), Reply. The list still scrolls. */
@Composable
private fun Modifier.replySwipe(r: DReplyRef?, reply: (DReplyRef) -> Unit): Modifier {
    if (r == null) return this
    val density = androidx.compose.ui.platform.LocalDensity.current
    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    var pull by remember(r.id) { mutableStateOf(0f) }
    return this.pointerInput(r.id) {
        detectHorizontalDragGestures(onDragEnd = { if (ReplyDraft.swipe(with(density) { pull.toDp().value }, 0f)) { haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress); reply(r) }; pull = 0f },
            onDragCancel = { pull = 0f }) { ch, dx -> val n = (pull + dx).coerceIn(0f, with(density) { 80.dp.toPx() }); if (n != pull || n > 0f) ch.consume(); pull = n }
    }.offset { androidx.compose.ui.unit.IntOffset(pull.toInt(), 0) }
}

/** Long-press on a message: Reply and Copy (the desktop's two under a message), then whatever else it has. */
@Composable
private fun ReplyMenuItems(e: DEntry, r: DReplyRef?, close: () -> Unit, reply: (DReplyRef) -> Unit, delete: (() -> Unit)? = null) {
    val copyContext = androidx.compose.ui.platform.LocalContext.current
    r?.let { DropdownMenuItem({ Text(Msg.reply_action, fontFamily = BpUi) }, { close(); reply(it) }, Modifier.testTag("thread.entry.reply.menu"), leadingIcon = { Icon(Icons.AutoMirrored.Filled.Reply, null) }) }
    if (e.text.isNotEmpty()) DropdownMenuItem({ Text(Msg.common_copy, fontFamily = BpUi) }, { close(); copyToClipboard(copyContext, e.text) }, Modifier.testTag("thread.entry.copy"), leadingIcon = { Icon(Icons.Default.ContentCopy, null) })
    // Delete message (feature `delete`): asked first (DeleteMessageDialog)
    delete?.let { d -> DropdownMenuItem({ Text(Msg.thread_msg_delete, fontFamily = BpUi, color = dcs.error) }, { close(); d() }, Modifier.testTag("thread.entry.delete"), leadingIcon = { Icon(Icons.Default.Delete, null, tint = dcs.error) }) }
}

/** The confirm of Delete message: what goes, and that an agent that read it still knows it. */
@Composable
private fun DeleteMessageDialog(title: String, dismiss: () -> Unit, go: () -> Unit) {
    AlertDialog(shape = dShapeDialog, onDismissRequest = dismiss, title = { Text(streamed(title)) }, text = { Text(Msg.thread_msg_delete_note, fontSize = 13.sp) },
        confirmButton = { TextButton({ dismiss(); go() }, Modifier.testTag("thread.delete.yes")) { Text(Msg.common_delete, color = dcs.error) } },
        dismissButton = { TextButton(dismiss) { Text(Msg.common_cancel) } })
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun EntryRow(tid: String, e: DEntry, reveal: (Int) -> Unit, goTo: (String) -> Unit = {}, reply: (DReplyRef) -> Unit = {}) {
    val rr = if (DataClient.has("reply")) ReplyDraft.of(e.id, e.kind, e.text, e.live) else null
    val replyLink: @Composable () -> Unit = { rr?.let { DMono(Msg.reply_action, dfaint, 11, Modifier.clickable { reply(it) }.testTag("thread.entry.reply")) } }
    // Delete message (feature `delete`): in the long-press menu of the person's and the agent's messages; the hub deletes it everywhere
    val canDel = DataClient.has("delete") && MessageDelete.of(e.id, e.kind, e.live, e.sending)
    var deleting by remember(e.id) { mutableStateOf(false) }
    val del: (() -> Unit)? = if (canDel) ({ deleting = true }) else null
    if (deleting) DeleteMessageDialog(Msg.thread_msg_delete_ask, { deleting = false }) { DataClient.deleteMessage(tid, e.id) }
    when (e.kind) {
        "user" -> Column(Modifier.fillMaxWidth().replySwipe(rr, reply).padding(start = 32.dp, end = 12.dp, top = 6.dp, bottom = 6.dp), horizontalAlignment = Alignment.End) {
            // a reply: what it answers, a tap goes there
            e.replyTo?.let { r -> DMono(Msg.gpui_b_in_reply_to(r.quote), dfaint, modifier = Modifier.clickable { goTo(r.id) }.padding(bottom = 3.dp).testTag("thread.entry.replyto")) }
            e.localImages.forEach { PicZoomable(it, 160, zoom = true); Spacer(Modifier.height(4.dp)) }
            e.attachments.filter { e.localImages.isEmpty() }.forEach { PicById(it.id, 160, zoom = true); Spacer(Modifier.height(4.dp)) }
            e.attached.forEach {
                MessageFile(it, tid)
            }
            // long-press: Reply, Copy, and Restore to before this when the hub has the snapshot before the turn this message started (asked first, with the snapshot's info)
            var menu by remember { mutableStateOf(false) }; var asking by remember { mutableStateOf(false) }
            val press = if (e.restore != null || rr != null || canDel) Modifier.combinedClickable(onClick = {}, onLongClick = { menu = true }) else Modifier
            if (e.text.isNotEmpty()) Box(Modifier.clip(dShapeCard).then(press).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(horizontal = 10.dp, vertical = 8.dp)) {
                LinkText(e.text, tid, color = dcs.onSurface, size = 14, lineHeight = 20, mono = false, refs = e.refs, links = e.links)
                DropdownMenu(menu, { menu = false }) {
                    ReplyMenuItems(e, rr, { menu = false }, reply, del)
                    if (e.restore != null) DropdownMenuItem({ Text(Msg.thread_restore_action, fontFamily = BpUi) }, { menu = false; asking = true }, Modifier.testTag("thread.entry.restore"))
                }
            }
            e.restore?.takeIf { asking }?.let { r ->
                AlertDialog(shape = dShapeDialog, onDismissRequest = { asking = false }, title = { Text(Msg.thread_restore_ask) },
                    text = { Column { Text(streamed(r.info), fontFamily = BpMono, fontSize = 12.sp); Spacer(Modifier.height(6.dp)); Text(Msg.thread_restore_note, fontSize = 13.sp) } },
                    confirmButton = { TextButton({ asking = false; DataClient.restore(tid, r) }, Modifier.testTag("thread.restore.yes")) { Text(Msg.thread_restore_go, color = dcs.error) } },
                    dismissButton = { TextButton({ asking = false }) { Text(Msg.common_cancel) } })
            }
            if (e.launched.isNotEmpty()) LaunchedThreadPills(tid, e.launched, alignEnd = true)
            Row(Modifier.padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                // spoken: the mic, and how sure the engine was (edited when typed in); just sent by voice: Undo, for a moment
                e.voice?.let { v ->
                    Icon(Icons.Default.Mic, Msg.voice_mark_tip(v.stt, ((v.conf ?: 0.0) * 100).toInt().toString()), tint = dfaint, modifier = Modifier.size(12.dp).testTag("thread.entry.voice"))
                    v.conf?.let { c -> DMono("${(c * 100).toInt()}%" + if (v.edited) " · " + Msg.voice_mark_edited else "", dfaint) }
                }
                DataVoice.recent?.takeIf { it.tid == tid && (e.clientId == it.cid || e.id == it.cid || e.id == "local:" + it.cid) }?.let {
                    DMono(Msg.voice_cmd_undo, dcs.primary, modifier = Modifier.clickable { DataVoice.unsend() }.testTag("thread.entry.undo"))
                }
                if (e.sending) DMono(Msg.thread_sending, dfaint)
                else if (!e.failed) { if (e.text.isNotBlank()) CopyButton(e.text, word = true, tag = "thread.entry.copy", size = 12); replyLink(); DMono(dStamp(e.at), dfaint) }
            }
            // a line of their own: beside a dictated one's mark the second is cut off on a narrow phone. And apart: one of the two cannot be undone
            if (e.failed) Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                DMono(Msg.android_send_retry, dcs.error, modifier = Modifier.clickable { DataClient.retry(tid, e) }.padding(vertical = 6.dp).testTag("thread.entry.retry"))
                DMono(Msg.queue_remove, modifier = Modifier.clickable { DataClient.removeNotSent(tid, e) }.padding(vertical = 6.dp).testTag("thread.entry.remove"))
            }
        }
        "assistant" -> if (e.push != null && e.push.items.isNotEmpty()) {
            PushCard(tid, e, e.push, rr, reply)
        } else Column(Modifier.fillMaxWidth().replySwipe(rr, reply).padding(horizontal = 14.dp, vertical = 6.dp)) {
            MdText(e.text, thread = tid, links = e.links, images = e.images, copy = CopyLookup.of(e.copy, DataClient.has("copy"), e.live), allowRelativePaths = threadAllowsRelativePaths(tid))
            // the pictures the reply names (the hub lists them as attachments or `images`), tap for the full size
            e.attachments.forEach { Spacer(Modifier.height(6.dp)); PicById(it.id, 240, zoom = true) }
            e.images.forEach { Spacer(Modifier.height(6.dp)); PicByReply(e.imageEntry.ifEmpty { e.id }, it, 240, tid) }
            e.files.filter { it.open == "download" || VideoMedia.isVideoName(it.name) }.forEach {
                MessageFile(DAttachedFile(it.name, it.path), tid)
            }
            if (e.launched.isNotEmpty()) LaunchedThreadPills(tid, e.launched, alignEnd = false)
            // the footer: the time, Reply; a long-press on it (the text keeps its own selection) is Reply and Copy
            if (!e.live) { var menu by remember { mutableStateOf(false) }
                Row(Modifier.padding(top = 4.dp).combinedClickable(onClick = {}, onLongClick = { if (rr != null || canDel) menu = true }), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    // Copy the whole message (its Markdown, as the desktop's Copy), beside Reply
                    DMono(dStamp(e.at), dfaint); replyLink(); if (e.text.isNotBlank()) CopyButton(e.text, word = true, tag = "thread.entry.copy", size = 12)
                    DropdownMenu(menu, { menu = false }) { ReplyMenuItems(e, rr, { menu = false }, reply, del) }
                } }
        }
        "tool", "step" -> Box(Modifier.padding(horizontal = 12.dp)) { ToolRow(e) { reveal(0) } }
        "ask" -> AskCard(tid, e)
        "handoff" -> HandoffCard(tid, e)
        "term" -> if (e.term != null && termsOn()) TermCard(e)
        else -> if (e.card == "review") ReviewSentCard(tid, e) else {
            // a hub note longer than two lines (the worktree, uncommitted design files) shows two lines and "…"; a tap opens it whole, a tap again
            // folds it. `long` is null until the folded text was measured; a short note is then drawn as before (links, selection).
            val said = if (e.tone == "warn") Tr.t(e.text) else e.text // the hub's own words
            var long by remember(e.id, said) { mutableStateOf<Boolean?>(null) }
            var open by remember(e.id) { mutableStateOf(false) }
            val md = said.contains('`') || !e.copy.isNullOrEmpty()
            Row(Modifier.fillMaxWidth().then(if (long == true) Modifier.clickable { open = !open }.testTag("thread.note.fold") else Modifier).padding(horizontal = 14.dp, vertical = 4.dp)) {
                val c = if (e.tone == "error") dcs.error else dcs.onSurfaceVariant
                if (e.label.isNotEmpty()) { Text(streamed(Tr.t(e.label)), color = c, fontFamily = BpMono, fontSize = 12.sp, fontWeight = FontWeight.Bold); Spacer(Modifier.width(8.dp)) }
                Column(Modifier.weight(1f)) {
                    if (long != false && !open) Text(streamed(if (md) said.replace("`", "") else said), color = c, fontFamily = BpMono, fontSize = 12.sp, lineHeight = if (md) 18.sp else androidx.compose.ui.unit.TextUnit.Unspecified,
                        maxLines = 2, overflow = TextOverflow.Ellipsis, onTextLayout = { if (long == null) long = it.hasVisualOverflow })
                    else if (md) MdText(said, thread = tid, copy = CopyLookup.of(e.copy, DataClient.has("copy")), color = c, fontSize = 12, mono = true, allowRelativePaths = threadAllowsRelativePaths(tid))
                    else LinkText(said, tid, color = c, size = 12)
                }
            }
        }
    }
}

/**
 * The person's code review as the Diff page sent it (data/1 `card: "review"`): what it is and how much of it, then the whole of it as the hub
 * wrote it: each comment's place, the lines it is on (a block that scrolls sideways, never cut to a line) and what was said.
 */
@Composable
private fun ReviewSentCard(tid: String, e: DEntry) {
    val (what, count) = reviewCardHead(Tr.t(e.label))
    val accent = dcs.primary
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).clip(dShapeCard).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
        .drawBehind { drawRect(accent, size = androidx.compose.ui.geometry.Size(3.dp.toPx(), size.height)) }.padding(start = 13.dp, end = 10.dp, top = 10.dp, bottom = 10.dp).testTag("thread.review.card"), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth().testTag("thread.review.card.head"), verticalAlignment = Alignment.CenterVertically) {
            Text(what, color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
            if (count.isNotEmpty()) Text(" · $count", Modifier.weight(1f), color = dfaint, fontFamily = BpUi, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis) else Spacer(Modifier.weight(1f))
            DMono(dStamp(e.at), dfaint)
        }
        if (e.text.isNotBlank()) MdText(e.text, thread = tid, links = e.links, copy = CopyLookup.of(e.copy, DataClient.has("copy")), allowRelativePaths = threadAllowsRelativePaths(tid))
    }
}

/** A line of a push card's Markdown (its headline, its folded body, its next step): bold, code and links drawn, a link opening what it names. */
@Composable
private fun PushInline(md: String, tid: String, size: Int, modifier: Modifier = Modifier, bold: Boolean = false, color: Color = dcs.onSurface, lines: Int = Int.MAX_VALUE) {
    val ctx = androidx.compose.ui.platform.LocalContext.current
    SideEffect { MdLinks.ctx = ctx.applicationContext; MdLinks.thread = tid }
    val scheme = dcs; val dark = !dlight
    val pal = remember(scheme, dark, color) { MdPalette(color, color, scheme.surfaceContainerHigh, scheme.primary, dark) }
    Text(mdInline(streamed(md), pal, allowRelativePaths = false), modifier, color = color, fontSize = size.sp, lineHeight = (size + 6).sp, fontFamily = BpUi,
        fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal, maxLines = lines, overflow = TextOverflow.Ellipsis)
}

/** The thread's unread push cards, over its timeline: how many, how many need the person, and Mark all read. */
@Composable
private fun PushBar(tid: String, list: List<DEntry>) {
    val unread = list.filter { it.push != null && !DataClient.pushAcked(it) }
    val count = unread.sumOf { it.push?.items?.size ?: 0 }
    if (count == 0) return
    val needs = unread.sumOf { e -> e.push?.items?.count { it.kind == "needs_you" } ?: 0 }
    Column(Modifier.fillMaxWidth().testTag("push.bar")) {
        Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.size(6.dp).clip(RoundedCornerShape(1.5.dp)).background(if (needs > 0) dwarn else dcs.primary))
            DMono(Msg.push_card_unread(count), dcs.onSurface, 11)
            if (needs > 0) DMono("· " + Msg.push_card_needyou(needs), dwarn, 11)
            Spacer(Modifier.weight(1f))
            DMono(Msg.push_card_markallread, dcs.onSurfaceVariant, 11, Modifier.clip(dShape).clickable { DataClient.pushAckAll(tid, list) }.padding(horizontal = 8.dp, vertical = 9.dp).testTag("push.ackall"))
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(dcs.outlineVariant))
    }
}

/**
 * A mailroom push card: one update, or a burst of them in one card. A hairline card on the panel colour, a small square and a word for what it is,
 * the hub's Markdown drawn as a reply's is (never a raw mark), its links as pills that wrap, and one line once it was read.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LaunchedThreadPills(tid: String, items: List<DLaunchedThread>, alignEnd: Boolean) {
    val pills = dedupeLaunchedThreads(items)
    if (pills.isEmpty()) return
    FlowRow(
        Modifier.fillMaxWidth().padding(top = 6.dp).testTag("thread.entry.launched"),
        horizontalArrangement = Arrangement.spacedBy(6.dp, if (alignEnd) Alignment.End else Alignment.Start),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        pills.forEach { item ->
            Row(
                Modifier.clip(CircleShape)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), CircleShape)
                    .clickable { DataClient.openLink(item.openUrl(), tid) }
                    .padding(horizontal = 10.dp, vertical = 5.dp)
                    .testTag("thread.entry.launched.pill"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                DMono(item.displayLabel(), dcs.onSurface, 11)
                DMono("↗", dcs.onSurface.copy(alpha = .7f), 10)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PushCard(tid: String, e: DEntry, push: DPush, rr: DReplyRef?, reply: (DReplyRef) -> Unit) {
    var expanded by remember(e.id) { mutableStateOf(false) }
    var openRows by remember(e.id) { mutableStateOf(emptySet<Int>()) }
    var openAcked by remember(e.id) { mutableStateOf(false) }
    val acked = DataClient.pushAcked(e)
    val ctx = androidx.compose.ui.platform.LocalContext.current
    fun toggleAck() { val next = !acked; if (next) openAcked = false; DataClient.pushAck(e, next) }
    if (push.items.isEmpty()) return
    val ok = dok; val warn = dwarn; val faint = dfaint; val scheme = dcs
    fun toneColor(t: String) = when (t) { "warn" -> warn; "ok" -> ok; "accent" -> scheme.primary; "bad" -> scheme.error; else -> scheme.onSurfaceVariant }

    @Composable fun Project(p: DProject) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            if (p.icon == "backplane") androidx.compose.foundation.Image(androidx.compose.ui.res.painterResource(if (scheme.background.luminance() > 0.5f) R.drawable.brand_light else R.drawable.brand_dark), null, Modifier.size(14.dp))
            else Icon(badgeGlyph(p.icon), null, tint = runCatching { Color(android.graphics.Color.parseColor(p.css)) }.getOrDefault(ok), modifier = Modifier.size(14.dp))
            DMono(p.title, scheme.onSurface, 11, Modifier.weight(1f), bold = true)
        }
    }

    // a card that was read: one line, opened again by a tap
    if (acked && !openAcked) {
        val first = push.items.first()
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 3.dp).clip(dShape).border(BorderStroke(1.dp, scheme.outlineVariant), dShape)
                .clickable { openAcked = true }.padding(horizontal = 11.dp, vertical = 8.dp).testTag("push.receipt"),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp),
        ) {
            Icon(Icons.Default.Check, null, tint = faint, modifier = Modifier.size(12.dp))
            DMono(if (push.items.size == 1) first.badge else Msg.push_card_updates(push.items.size), faint, 10, bold = true)
            Column(Modifier.weight(1f)) {
                first.project?.let { Project(it) }
                Text(streamed(first.title), color = scheme.onSurfaceVariant, fontSize = 13.sp, fontFamily = BpUi, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            DMono(dStamp(e.at), faint, 10)
        }
        return
    }

    /** What an update is: a small square in its colour and its word (an outline once read). */
    @Composable fun Kind(tone: String, label: String) {
        val c = if (acked) faint else toneColor(tone)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            Box(Modifier.size(6.dp).clip(RoundedCornerShape(1.5.dp)).then(if (acked) Modifier.border(BorderStroke(1.dp, c), RoundedCornerShape(1.5.dp)) else Modifier.background(c)))
            DMono(label, c, 10, bold = true)
        }
    }
    @Composable fun Ack() {
        Box(Modifier.clip(dShape).clickable { toggleAck() }.defaultMinSize(minWidth = 36.dp, minHeight = 32.dp).testTag("push.ack"), contentAlignment = Alignment.Center) {
            if (acked) DMono(Msg.push_card_markunread, scheme.onSurfaceVariant, 11, Modifier.padding(horizontal = 6.dp))
            else Icon(Icons.Default.Check, Msg.push_card_markread, tint = scheme.onSurfaceVariant, modifier = Modifier.size(15.dp))
        }
    }
    @Composable fun Pill(l: DPushLink, primary: Boolean) {
        val c = if (primary) scheme.primary else scheme.onSurface
        Row(
            Modifier.clip(CircleShape).border(BorderStroke(1.dp, if (primary) scheme.primary else scheme.outlineVariant), CircleShape)
                .clickable {
                    // outside Backplane (a pull request, a release): the system's browser; a thread, a room or a file: the hub resolves it
                    val u = l.url.trim()
                    if (pushLinkIsWeb(u)) { MdLinks.ctx = ctx.applicationContext; MdLinks.thread = tid; MdLinks.open(u) } else DataClient.openLink(u, tid)
                }.padding(horizontal = 10.dp, vertical = 5.dp).testTag("push.link"),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            DMono(l.label, c, 11)
            DMono("↗", c.copy(alpha = .7f), 10)
        }
    }
    /** The body (its preview while folded), the next step, the links and the checks of one item. */
    @Composable fun Detail(item: DPushItem, folds: Boolean, open: Boolean, toggle: () -> Unit) {
        if (item.bodyText.isNotEmpty()) {
            if (folds && !open && item.previewMd.isNotEmpty()) PushInline(item.previewMd, tid, 13, lines = 4)
            else MdText(item.bodyText, thread = tid, fontSize = 12, allowRelativePaths = false)
            if (folds && item.previewMd.isNotEmpty()) DMono(if (open) Msg.push_card_less else Msg.push_card_more, scheme.onSurfaceVariant, 11, Modifier.clip(dShape).clickable { toggle() }.padding(vertical = 4.dp).testTag("push.more"))
        }
        if (item.nextText.isNotEmpty()) {
            Row(horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                DMono(Msg.push_card_next, scheme.primary, 10, Modifier.alignByBaseline(), bold = true)
                PushInline(item.nextText, tid, 13, Modifier.weight(1f).alignByBaseline())
            }
        }
        val links = item.shownLinks
        if (links.isNotEmpty() || item.checks == "passed" || item.checks == "failed") {
            FlowRow(Modifier.fillMaxWidth().padding(top = 1.dp), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                links.forEachIndexed { i, l -> Pill(l, item.kind == "needs_you" && i == 0) }
                if (item.checks == "passed") DMono("✓ " + Msg.push_card_checks_passed, ok, 11, Modifier.align(Alignment.CenterVertically).padding(start = 2.dp))
                else if (item.checks == "failed") DMono("✕ " + Msg.push_card_checks_failed, scheme.error, 11, Modifier.align(Alignment.CenterVertically).padding(start = 2.dp))
            }
        }
    }

    val urgent = push.urgent && !acked
    Column(
        Modifier.fillMaxWidth().replySwipe(rr, reply).padding(horizontal = 12.dp, vertical = 5.dp)
            .clip(dShapeCard).background(scheme.surfaceContainer).border(BorderStroke(1.dp, if (urgent) warn else scheme.outlineVariant), dShapeCard)
            .testTag("push.card"),
    ) {
        if (push.items.size == 1) {
            val item = push.items.first()
            Column(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(Modifier.fillMaxWidth().offset(x = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                    Kind(item.tone, item.badge)
                    Column(Modifier.weight(1f)) {
                        item.project?.let { Project(it) }
                        if (item.source.isNotEmpty()) DMono(item.source, scheme.onSurfaceVariant, 11)
                    }
                    DMono(dStamp(e.at), faint, 11)
                    Ack()
                }
                PushInline(item.titleText, tid, 15, bold = true)
                Detail(item, folds = true, open = expanded) { expanded = !expanded }
            }
        } else {
            val needs = push.items.count { it.kind == "needs_you" }
            Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                Kind(if (push.urgent) "warn" else push.items.first().tone, Msg.push_card_updates(push.items.size))
                if (needs > 0) DMono("· " + Msg.push_card_needyou_caps(needs), warn, 10, bold = true)
                Spacer(Modifier.weight(1f))
                DMono(if (expanded) Msg.push_card_collapse else Msg.push_card_expand, scheme.onSurfaceVariant, 11, Modifier.clip(dShape).clickable { expanded = !expanded }.padding(horizontal = 4.dp, vertical = 9.dp).testTag("push.expand"))
                DMono(dStamp(e.at), faint, 11)
                Ack()
            }
            push.items.forEachIndexed { idx, item ->
                val must = item.kind == "needs_you"
                val hasDetail = item.bodyText.isNotEmpty() || item.nextText.isNotEmpty() || item.checks.isNotEmpty() || item.shownLinks.isNotEmpty() || item.title.length > 44
                val open = expanded || must || idx in openRows
                val opens = hasDetail && !must && !expanded
                Box(Modifier.fillMaxWidth().height(1.dp).background(scheme.outlineVariant))
                Column(
                    Modifier.fillMaxWidth().then(if (opens) Modifier.clickable { openRows = if (idx in openRows) openRows - idx else openRows + idx } else Modifier)
                        .padding(horizontal = 12.dp, vertical = 10.dp).testTag("push.row"),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    item.project?.let { Project(it) }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Box(Modifier.alignByBaseline()) { Kind(item.tone, item.badge) }
                        if (open) PushInline(item.titleText, tid, 14, Modifier.weight(1f).alignByBaseline(), bold = true)
                        else Text(streamed(item.title), color = scheme.onSurface, fontSize = 14.sp, fontFamily = BpUi, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).alignByBaseline())
                        if (opens) DMono(if (open) "⌄" else "›", faint, 13, Modifier.alignByBaseline())
                    }
                    if (open) Detail(item, folds = false, open = true) {}
                }
            }
        }
    }
}

/** A `/give` received: the way back, the summary, the note, and what the work touched, each reference opening what it names (the hub's `link.resolve`). */
@Composable
private fun HandoffCard(tid: String, e: DEntry) {
    val h = e.handoff ?: return
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).clip(dShapeCard).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(10.dp).testTag("handoff.card")) {
        val from = "backplane://thread/${h.from}"
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            val backLabel = if (h.fromMachine.isEmpty()) Msg.android_handoff_from(h.title) else "‹ Moved from ${h.fromMachine} · ${h.title}"
            DMono(backLabel, dcs.primary, 11, Modifier.weight(1f).clickable { DataClient.openLink(from, tid) }.testTag("handoff.back"))
            val gitStatus = when (h.gitStatus) { "applied" -> "patch applied"; "saved_patch" -> "patch saved"; "clean", "" -> ""; else -> h.gitStatus }
            val gitBadge = listOf(h.gitBranch, gitStatus).filter { it.isNotEmpty() }.joinToString(" · ")
            if (gitBadge.isNotEmpty()) {
                DMono(gitBadge, dcs.primary, 10, Modifier.clip(dShape).background(dcs.surfaceContainer).padding(horizontal = 6.dp, vertical = 2.dp).testTag("handoff.git"))
            }
        }
        Text(streamed(h.summary), color = dcs.onSurface, fontSize = 14.sp, fontFamily = BpUi, modifier = Modifier.padding(top = 6.dp).testTag("handoff.summary"))
        if (h.note.isNotEmpty()) DMono(Msg.android_handoff_note(h.note), dcs.onSurfaceVariant, 12, Modifier.padding(top = 4.dp), lines = 4)
        h.refs.forEachIndexed { i, r ->
            val mark = when (r.kind) { "thread" -> "▸"; "message" -> "“"; "board" -> "▦"; else -> "·" }
            Row(Modifier.fillMaxWidth().padding(top = 6.dp).clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).clickable { DataClient.openLink(if (r.kind == "file" || r.kind == "board") PATH_SCHEME + r.url else r.url, r.thread) }.padding(horizontal = 8.dp, vertical = 6.dp).testTag("handoff.ref.$i")) {
                DMono(mark, dcs.primary, 12, bold = true); Spacer(Modifier.width(8.dp)); DMono(r.label, dcs.onSurface, 12, Modifier.weight(1f))
            }
        }
    }
}

private fun wireRows(rows: org.json.JSONArray?): List<org.json.JSONObject> =
    if (rows == null) emptyList() else (0 until rows.length()).mapNotNull(rows::optJSONObject)

@Composable
private fun BotTasksPanel(bot: String, threadState: String?) {
    val uiScope = rememberCoroutineScope()
    val online = DataClient.conn == DataClient.Conn.ONLINE
    var rows by remember { mutableStateOf(emptyList<org.json.JSONObject>()) }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    var recent by remember { mutableStateOf(false) }
    suspend fun load() {
        if (!online) return
        val params = org.json.JSONObject().put("bot_id", bot)
        try {
            rows = wireRows(DataClient.call("bot.tasks.get", params).optJSONArray("tasks"))
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // A failed refresh leaves the last rows in place.
        }
    }
    LaunchedEffect(online, threadState) { load() }
    val (finished, active) = rows.partition { it.optString("state") in setOf("succeeded", "cancelled") }
    if (rows.isEmpty() && !failed) return
    Column(Modifier.fillMaxWidth().padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (failed) DText(Msg.gpui_c_kicad_try_again, dcs.error, 13)
        val shown = if (recent) active + finished else active
        for (row in shown) {
            val state = row.optString("state")
            val args = HubSays.args(row.optJSONArray("args"))
            val titleArgs = HubSays.args(row.optJSONArray("title_args"))
            val machine = args["machine"] as? String
            val project = titleArgs["project"] as? String
            val status = if (state == "reserved" && !machine.isNullOrBlank() && !project.isNullOrBlank())
                Msg.task_predispatch_statement(machine, project)
                else HubSays.line(row.optString(APPROVAL_LABEL_KEY), args)
            if (status == null) continue
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                HubSays.line(row.optString("title_key"), titleArgs)?.let { DText(it, dcs.onSurface, 14, bold = true, lines = 3) }
                DText(status, if (row.optString("tone") == "danger") dcs.error else dcs.onSurfaceVariant, 13, lines = 5)
                HubSays.line(row.optString("reason_code"))?.let { DText(it, dcs.onSurfaceVariant, 13, lines = 5) }
                for (action in wireRows(row.optJSONArray("allowed_actions"))) {
                    val id = action.optString("id")
                    if (id == "run_again" && state == "outcome_unknown") continue
                    val label = HubSays.line(action.optString(APPROVAL_LABEL_KEY)) ?: continue
                    DBtn(label, false, online && !busy) {
                        if (!busy) {
                            busy = true
                            failed = false
                            uiScope.launch {
                                try {
                                    val params = org.json.JSONObject()
                                        .put("bot_id", row.getString("bot_id")).put("action_id", row.getString("action_id")).put("action", id)
                                    val updated = DataClient.call("bot.tasks.act", params)
                                    rows = rows.map { if (it.optString("action_id") == updated.optString("action_id")) updated else it }
                                } catch (cancelled: kotlinx.coroutines.CancellationException) {
                                    throw cancelled
                                } catch (_: Exception) {
                                    failed = true
                                } finally {
                                    busy = false
                                }
                                load()
                            }
                        }
                    }
                }
            }
        }
        if (finished.isNotEmpty()) {
            DBtn(Msg.task_history, false, small = true) { recent = !recent }
        }
    }
}

private const val APPROVAL_LABEL_KEY = "label_key"
internal const val APPROVAL_UNTIL_TIME = "until_time"

private fun approvalLine(card: org.json.JSONObject, label: String, args: String): String? =
    HubSays.line(card.optString(label), HubSays.args(card.optJSONArray(args)))

@Composable
private fun ProjectedApproval(card: org.json.JSONObject, summary: String, open: Boolean, update: (org.json.JSONObject) -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var stale by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf(false) }
    var longer by remember { mutableStateOf(false) }
    val enabled = !busy && DataClient.conn == DataClient.Conn.ONLINE

    fun answer(grant: String = "once", until: Long? = null, deny: Boolean = false) {
        if (busy || !enabled) return
        busy = true
        failure = false
        scope.launch {
            try {
                val params = org.json.JSONObject().put("id", card.getString("approval_id")).put("scope", grant).put("deny", deny)
                if (until != null) params.put("until_ms", until)
                val result = DataClient.call("approval.cards.act", params)
                stale = result.optBoolean("stale")
                result.optJSONObject("card")?.let(update)
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                failure = true
            } finally {
                busy = false
            }
        }
    }

    Column(
        Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)
            .clip(dShapeCard).background(dcs.surfaceVariant).padding(12.dp).testTag("ask.card"),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        DText(summary, dcs.onSurface, 15, bold = true, lines = 8)
        if (failure) DText(Msg.gpui_c_kicad_try_again, dcs.error, 13)
        val outcome = approvalLine(card, "outcome_label_key", "outcome_args")
        if (stale || (!open && outcome == null)) DText(Msg.approval_stale, dcs.onSurfaceVariant, 13, lines = 4)
        if (outcome != null) {
            DText(outcome, dcs.onSurfaceVariant, 14, lines = 4)
        } else if (open && !stale) {
            approvalLine(card, "expiry_label_key", "expiry_args")?.let { DText(it, dcs.onSurfaceVariant, 13, lines = 4) }
            val tool = (HubSays.args(card.optJSONArray("args"))["action"] as? String).orEmpty().trim()
            val actions = card.optJSONArray("allowed_actions")
            for (i in 0 until (actions?.length() ?: 0)) {
                val action = actions?.optJSONObject(i) ?: continue
                val label = approvalLine(action, APPROVAL_LABEL_KEY, "args") ?: continue
                when (action.optString("id")) {
                    "allow_once" -> DBtn(label, true, enabled) { answer() }
                    "allow_session" -> if (tool.isNotEmpty()) {
                        DBtn(Msg.approval_action_session_tool(tool), false, enabled, lines = 3) { answer("session") }
                    }
                    "allow_project" -> {
                        val project = (HubSays.args(action.optJSONArray("args"))["project"] as? String).orEmpty()
                        if (tool.isNotEmpty() && project.isNotEmpty()) {
                            DBtn(Msg.approval_action_project_tool(tool, project), false, enabled, lines = 3) { answer("this_project") }
                        }
                    }
                    "deny" -> DBtn(label, false, enabled, danger = true) { answer(deny = true) }
                    "allow_until" -> {
                        val scopes = card.optJSONArray("scopes")
                        val presets = (0 until (scopes?.length() ?: 0)).asSequence().mapNotNull { scopes?.optJSONObject(it) }
                            .firstOrNull { it.optString("scope") == APPROVAL_UNTIL_TIME }?.optJSONArray("presets")
                        if (tool.isNotEmpty() && presets != null && presets.length() > 0) {
                            DText(Msg.approval_action_longer_tool(tool), dcs.onSurfaceVariant, 13, lines = 5)
                            Box {
                                DBtn(Msg.approval_action_allow_longer, false, enabled) { longer = true }
                                DropdownMenu(expanded = longer, onDismissRequest = { longer = false }) {
                                    for (index in 0 until presets.length()) {
                                        val preset = presets.optJSONObject(index) ?: continue
                                        val until = preset.optLong("until_ms")
                                        val title = HubSays.line(action.optString(APPROVAL_LABEL_KEY), HubSays.args(preset.optJSONArray("args")))
                                        if (until > 0 && title != null) DropdownMenuItem(text = { Text(streamed(title)) }, onClick = {
                                            longer = false
                                            answer(APPROVAL_UNTIL_TIME, until)
                                        })
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/** What was typed for a question that was closed without an answer. */
@Composable private fun Stayed(words: String) {
    if (words.isEmpty()) return
    DMono(Msg.surface_not_sent, dcs.error, 11)
    androidx.compose.foundation.text.selection.SelectionContainer { Text(streamed(words), color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp, modifier = Modifier.testTag("ask.stayed")) }
}

/** What a closed question's card says of its answer: a dismissed one (an empty answer, or a plan's Dismiss) says so. */
internal fun answeredLine(a: DAsk, answer: String): String =
    if (answer.isEmpty() || a.kind == "plan" && answer == "dismiss") Msg.ask_dismissed else Msg.android_ask_answered(a.options.firstOrNull { it.id == answer }?.label?.let(Tr::t) ?: answer)

/** The × in a card's corner that puts it away for good. */
@Composable
private fun DismissX(label: String, tag: String, drop: () -> Unit) =
    IconButton(onClick = drop, modifier = Modifier.size(36.dp).testTag(tag)) { Icon(Icons.Default.Close, label, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)) }

@Composable
private fun AskCard(tid: String, e: DEntry) {
    val a = e.ask
    val hub = DataClient.usingKey
    var approval by remember(hub, a?.id) { mutableStateOf<org.json.JSONObject?>(null) }
    LaunchedEffect(hub, DataClient.conn, a?.id, a?.open) {
        if (a?.kind != "approval" || !a.open || !DataClient.has("approvalcards") || DataClient.conn != DataClient.Conn.ONLINE) return@LaunchedEffect
        approval = null
        val cards = runCatching { DataClient.call("approval.cards.get").optJSONArray("cards") }.getOrNull()
        if (cards != null) approval = (0 until cards.length()).asSequence()
            .mapNotNull { cards.optJSONObject(it) }.firstOrNull { it.optString("approval_id") == a.id }
    }
    val projected = approval
    val summary = projected?.let { approvalLine(it, APPROVAL_LABEL_KEY, "args") }
    if (projected != null && summary != null) {
        key(hub, a?.id) { ProjectedApproval(projected, summary, a?.open == true) { approval = it } }
        return
    }
    // the words typed here are on disk as they are typed, as a thread's draft: scrolling, Back and an app that ended keep them, until the question is answered
    val box = remember(hub, tid, a?.id) { DataClient.box(BoxDraft.ask(tid, a?.id ?: "")) }
    val kept = remember(box) { if (a?.open == true) DataClient.draft(box) else "" }
    var stayed by remember(box) { mutableStateOf("") } // closed without an answer while the message field had words of its own
    LaunchedEffect(box, a?.open) { stayed = if (a?.open == false) DataClient.askClosed(tid, box, a.answered) else "" }
    var answer by remember(box) { mutableStateOf(kept) }
    var selected by remember(e.id) { mutableStateOf(setOf<String>()) }
    var revising by remember(box) { mutableStateOf(kept.isNotEmpty()) }
    var revision by remember(box) { mutableStateOf(kept) }
    var expanded by remember(e.id) { mutableStateOf(false) }
    var copied by remember(e.id) { mutableStateOf(false) }
    val copyContext = androidx.compose.ui.platform.LocalContext.current
    val scope = rememberCoroutineScope()
    val isPlan = a?.kind == "plan"
    val isInput = a?.kind == "input"
    val border = if (a?.open == true) (if (isPlan || isInput) dinput else dcs.error) else dcs.outlineVariant

    if (a != null && isPlan) {
        val content = a.question.ifEmpty { e.text }
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)
                .clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, border), dShapeCard)
                .height(IntrinsicSize.Min).testTag("ask.card"),
        ) {
            if (a.open) Box(Modifier.width(3.dp).fillMaxHeight().background(dinput))
            Column(Modifier.weight(1f).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    DMono(if (a.head.isNotEmpty()) Tr.t(a.head) else Msg.ask_plan, dcs.onSurface, 12, bold = true)
                    if (a.open) {
                        DMono(
                            Msg.gpui_ask_plan_ready,
                            dinput,
                            10,
                            Modifier.border(BorderStroke(1.dp, dinput.copy(alpha = 0.65f)), CircleShape).padding(horizontal = 7.dp, vertical = 1.dp),
                            bold = true,
                        )
                    }
                    Spacer(Modifier.weight(1f))
                    DBtn(if (copied) Msg.mobile_plan_copied else Msg.common_copy, false, small = true, modifier = Modifier.testTag("ask.copy")) {
                        copyToClipboard(copyContext, content)
                        copied = true
                        scope.launch { kotlinx.coroutines.delay(1500); copied = false }
                    }
                    DBtn(if (expanded) Msg.gpui_mgmt_plan_compact else Msg.gpui_mgmt_plan_expand, false, small = true, modifier = Modifier.testTag("ask.expand")) {
                        expanded = !expanded
                    }
                }
                Box(
                    Modifier.fillMaxWidth()
                        .then(if (expanded) Modifier else Modifier.heightIn(max = 260.dp).verticalScroll(rememberScrollState()))
                        .clip(dShape)
                        .background(dcs.background)
                        .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
                        .padding(10.dp),
                ) {
                    MdText(content, thread = tid, copy = CopyLookup(null))
                }
                if (a.open) {
                    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        a.options.forEach { o ->
                            val primary = o.id == "accept" || o.id == "implement"
                            DBtn(Tr.t(o.label), primary, true, Modifier.testTag("ask.opt.${o.id}"), small = false) {
                                DataClient.answer(tid, a.id, o.id)
                            }
                        }
                        if (a.revise) {
                            DBtn(Msg.gpui_ask_plan_revise, revising, true, Modifier.testTag("ask.opt.revise"), small = false) {
                                revising = !revising
                            }
                        }
                    }
                    if (a.revise && revising) {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            DField(revision, { revision = it; DataClient.setDraft(box, it) }, Msg.gpui_ask_plan_reviseph, Modifier.testTag("ask.revise.input"), lines = 3)
                            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                DBtn(Msg.gpui_ask_plan_sendrev, true, revision.isNotBlank(), Modifier.testTag("ask.revise.send"), small = true) {
                                    val fb = revision.trim()
                                    if (fb.isNotEmpty()) DataClient.answer(tid, a.id, "revise:$fb") // (the field and its words stay until the hub has them)
                                }
                                DBtn(Msg.common_cancel, false, true, small = true) {
                                    revising = false
                                    revision = ""; DataClient.setDraft(box, "")
                                }
                            }
                        }
                    }
                } else if (a.answered != null) {
                    DMono(answeredLine(a, a.answered))
                }
                Stayed(stayed)
            }
        }
        return
    }

    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, border), dShapeCard).padding(12.dp).testTag("ask.card")) {
        val heading = if (a != null && a.head.isNotEmpty()) Tr.t(a.head) else if (a?.open == true) Msg.android_ask_open else Msg.android_ask_done
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DMono(heading, dfaint, 11, Modifier.weight(1f), lines = Int.MAX_VALUE)
            // a sign-in card has its own Cancel; an approval's Deny is its way out
            if (a != null && a.dismissable) DismissX(Msg.approval_dismiss, "ask.dismiss") { DataClient.answer(tid, a.id, "") }
        }
        Text(streamed(a?.question ?: e.text), color = dcs.onSurface, fontSize = 13.sp, fontFamily = BpMono, modifier = Modifier.padding(vertical = 6.dp))
        if (a != null && a.open) {
            val hasOptions = a.options.isNotEmpty()
            val isMulti = a.multi && hasOptions
            val showOther = !hasOptions || a.allowOther
            if (hasOptions) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    a.options.forEach { o ->
                        val isOn = selected.contains(o.id)
                        val lbl = if (isMulti) "${if (isOn) "✓" else "○"} ${Tr.t(o.label)}" else Tr.t(o.label)
                        val fullLbl = if (o.description.isNotEmpty()) "$lbl — ${o.description}" else lbl
                        DBtn(fullLbl, if (isMulti) isOn else (o.id == "accept" || o.id == "implement"), true, Modifier.fillMaxWidth().testTag("ask.opt.${o.id}"), lines = Int.MAX_VALUE, danger = !isMulti && (o.id == "deny" || o.id == "decline")) {
                            if (isMulti) {
                                selected = if (isOn) selected - o.id else selected + o.id
                            } else {
                                DataClient.answer(tid, a.id, o.id)
                            }
                        }
                    }
                }
            }
            if (showOther || isMulti) {
                Spacer(Modifier.height(6.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (showOther) {
                        val ph = if (hasOptions) Tr.t(if (isMulti) "Or type another answer" else "Or type an answer") else Msg.android_ask_answer
                        Box(Modifier.weight(1f)) { DField(answer, { answer = it; DataClient.setDraft(box, it) }, ph, Modifier.testTag("ask.answer")) }
                    }
                    val combined = if (isMulti) {
                        val parts = a.options.filter { selected.contains(it.id) }.map { it.id }.toMutableList()
                        val extra = answer.trim()
                        if (extra.isNotEmpty() && !parts.contains(extra)) parts.add(extra)
                        parts.joinToString(", ")
                    } else answer.trim()
                    DBtn(if (isMulti) Tr.t("Submit") else Msg.composer_send, true, combined.isNotBlank()) {
                        DataClient.answer(tid, a.id, combined)
                    }
                }
            }
        } else if (a?.answered != null) DMono(answeredLine(a, a.answered))
        Stayed(stayed)
    }
}

/** How a bot is, in words, at the end of its row. */
@Composable
private fun BotSays(b: DataClient.Bot, modifier: Modifier = Modifier) {
    // folded away, its threads still say that one asks, failed or works
    val w = b.work; val asks = w.folded && w.needs > 0; val failed = w.folded && w.failed > 0; val works = w.folded && w.running > 0
    Text(streamed(if (asks) Msg.sidebar_needs else if (failed) Msg.notify_failed else if (works) Msg.gpui_sections_running(w.running) else onMachine(Tr.t(b.note).ifEmpty { Msg.bots_mood_sleep }, b.mark)),
        color = if (asks || failed) dcs.error else if (works) dcs.primary else dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
        textAlign = androidx.compose.ui.text.style.TextAlign.End, modifier = modifier)
}
/** The chevron that folds a bot's threads away or back; the hub keeps it, as a project's. Nothing for a bot that has none. */
@Composable
private fun BotFold(w: DataClient.Work) {
    if (w.key.isEmpty()) return
    Box(Modifier.size(48.dp).clickable { DataClient.rowAct("project-fold", w.key) }.testTag("home.bot.fold.${w.key}"), contentAlignment = Alignment.Center) {
        Icon(if (w.folded) Icons.Default.ChevronRight else Icons.Default.ExpandMore, if (w.folded) Msg.common_show else Msg.common_hide, tint = dfaint, modifier = Modifier.size(16.dp))
    }
}
/** The threads a bot owns, under its row: a project's thread rows, one step in. `all`: the bots whose "n more" was pressed. */
private fun androidx.compose.foundation.lazy.LazyListScope.botWork(b: DataClient.Bot, all: Set<String>, setAll: (Set<String>) -> Unit, open: (String) -> Unit) {
    val on = b.id in all
    items(b.work.shown(on), key = { "bw:${b.id}:${it.id}" }) { r -> SectionThread(r, indent = 35, owned = true, open = open) }
    if (b.work.more > 0) item(key = "bw.more:${b.id}") {
        Row(Modifier.fillMaxWidth().height(36.dp).clickable { setAll(if (on) all - b.id else all + b.id) }.padding(start = 61.dp).testTag("home.bot.more.${b.id}"), verticalAlignment = Alignment.CenterVertically) { DMono(if (on) Msg.todos_fewer else Msg.web_bots_more(b.work.more), dfaint, 11) }
    }
}
/** A bot row's cat (feature cats; the uberbot's larger, as the desktop's sidebar has it), or null: the row keeps its @. */
private fun botCat(b: DataClient.Bot): (@Composable () -> Unit)? =
    if (!DataClient.has("cats")) null else ({ BotCat(b.look, b.color, if (b.uber) 56.dp else 28.dp) })

/** Delete bot's confirm (a long press on a bot row, or Settings' Bots): the hub's words (`ask`: the bot by name, what goes with it), then `bot.delete`. */
@Composable
internal fun BotDeleteDialog(b: DataClient.Bot, done: () -> Unit) {
    val del = rememberCoroutineScope()
    AlertDialog(shape = dShapeDialog, onDismissRequest = done, title = { Text(streamed(b.ask.title.ifEmpty { "" }.let { if (it.isEmpty()) Msg.native_bot_delete_ask(b.name) else Tr.t(it) })) },
        text = if (b.ask.body.isEmpty()) null else ({ Text(streamed(Tr.t(b.ask.body)), Modifier.testTag("bot.delete.body")) }),
        confirmButton = { TextButton({ done(); del.launch { runCatching { DataClient.botDelete(b.id) } } }, Modifier.testTag("bot.delete.yes")) { Text(streamed(if (b.ask.yes.isEmpty()) Msg.bots_delete else Tr.t(b.ask.yes)), color = dcs.error) } },
        dismissButton = { TextButton(done) { Text(Msg.common_cancel) } })
}

/** Settings' Bots: this hub's bots the hub offers Delete bot for (`bots.list` rows with `delete`; never the uberbot), each with Delete bot. */
@Composable
internal fun BotsSettings() {
    LaunchedEffect(Unit) { runCatching { DataClient.loadBots() } }
    val bots = DataClient.bots.filter { it.delete || it.mode.isNotEmpty() }
    val scope = rememberCoroutineScope()
    if (bots.isEmpty()) return
    var ask by remember { mutableStateOf<DataClient.Bot?>(null) }
    SettingsSection(Msg.bots_settings_head, upper = true)
    bots.forEach { b ->
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(streamed(b.name), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpMono, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (b.delete) DBtn(Msg.bots_delete, false, modifier = Modifier.testTag("settings.bot.delete.${b.id}"), danger = true) { ask = b }
        }
        if (b.mode.isNotEmpty()) Row(Modifier.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(Msg.bots_mode_do_own, Modifier.weight(1f), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp)
            Switch(b.mode == "coordinator", { on -> scope.launch { runCatching { DataClient.botMode(b.id, on) } } }, Modifier.testTag("settings.bot.mode.${b.id}"))
        }
    }
    ask?.let { b -> BotDeleteDialog(b) { ask = null } }
    DLine()
}

// ---- settings, folders, new thread
/** Add project: Open folder (a folder on the hub's machine) or, when the hub has it (feature "clone"), Clone from git. */
@Composable
private fun FolderScreen(ask: CloneAsk?, back: () -> Unit, added: (String) -> Unit, cloned: (String?) -> Unit) {
    val scope = rememberCoroutineScope()
    val can = DataClient.has("clone")
    // on Clone from git when /project named a repository, or while a clone this phone started runs
    var clone by remember { mutableStateOf(can && (ask != null || Clones.jobs[Clones.following]?.running == true)) }
    val shares = LocalShares.current
    ShareOrigin { clone }
    var err by remember { mutableStateOf("") }
    Column(Modifier.fillMaxSize()) {
        DBar(Msg.project_create, back)
        if (can) ModeSwitch(clone) { shares.onOriginChange(clone, it); clone = it }
        if (can && clone) Box(Modifier.weight(1f)) { CloneBody(ask, cloned) }
        else Box(Modifier.weight(1f)) {
            FolderBrowser(null, Msg.android_folder_use, "folders.use", err) { cur -> scope.launch { try { added(DataClient.addProject(cur).id) } catch (e: Exception) { err = e.message ?: "" } } }
        }
    }
}
/** The hub machine's folders (dirs.list) from [start] (null: the hub's own start), and a button that takes the one shown. */
@Composable
internal fun FolderBrowser(start: String?, label: String, tag: String, refusal: String = "", use: (String) -> Unit) {
    var path by remember { mutableStateOf(start) }
    ShareOrigin { path }
    var cur by remember { mutableStateOf("") }
    var parent by remember { mutableStateOf<String?>(null) }
    var dirs by remember { mutableStateOf<List<String>>(emptyList()) }
    var err by remember { mutableStateOf("") }
    LaunchedEffect(path) { try { val (p, par, d) = DataClient.dirs(path); cur = p; parent = par; dirs = d; err = "" } catch (e: Exception) { err = e.message ?: "" } }
    Column(Modifier.fillMaxSize()) {
        DMono(cur, dcs.onSurface, 12, Modifier.padding(12.dp))
        err.ifEmpty { refusal }.takeIf { it.isNotEmpty() }?.let { Text(streamed(Tr.t(it)), color = dcs.error, modifier = Modifier.padding(horizontal = 12.dp)) }
        LazyColumn(Modifier.weight(1f)) {
            if (parent != null) item { FolderRow("..") { path = parent } }
            items(dirs) { d -> FolderRow(d) { path = cur.trimEnd('/') + "/" + d } }
        }
        DLine()
        Box(Modifier.padding(12.dp)) { DBtn(label, true, cur.isNotEmpty(), Modifier.testTag(tag)) { use(cur) } }
    }
}
@Composable private fun FolderRow(name: String, onClick: () -> Unit) {
    Column(Modifier.clickable(onClick = onClick)) {
        Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically) { Icon(Icons.Default.Folder, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp)); Spacer(Modifier.width(10.dp)); Text(streamed(name), color = dcs.onSurface, fontSize = 14.sp) }
        DLine()
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NewThreadScreen(project: String, back: () -> Unit, created: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    // the words are on disk as they are typed, as a thread's draft: Back and an app the system ended keep them, until the thread exists
    val box = remember { DataClient.box("new/$project") }
    var text by remember { mutableStateOf(DataClient.draft(box)) }
    var err by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    // a Start pressed here that the hub has not answered: the page shows what it goes with, and every change takes it back
    val wait = DataClient.waiting(box)
    var choice by remember { mutableStateOf(wait?.choice ?: DNewThreadChoice()) }
    var chip by remember { mutableStateOf("") }
    var approval by remember { mutableStateOf("") } // the approval level it starts with, the hub's word
    var picking by remember { mutableStateOf(false) }
    var pickAt by remember { mutableStateOf("") } // the picker's page to open on: the approvals', from their own line
    // a thread can start with pictures, as a reply carries them: the same Attach and Draw as a thread's composer, sent with the first message
    val pending = remember { mutableStateListOf<ByteArray>().apply { addAll(DataClient.waitPictures(box)) } }
    LaunchedEffect(DataClient.conn) { err = BoxDraft.still(err, Msg.android_offline_cap, DataClient.conn == DataClient.Conn.ONLINE) }
    val owner = DataClient.projects.firstOrNull { it.id == project || it.newOn.any { n -> n.value == project } }
    val title = owner?.title ?: ""
    // where it runs (D6): the hub's choice first ("runs on desktop"); the line opens the machine picker when the project is on more than one
    var target by remember { mutableStateOf(wait?.project ?: project) }
    LaunchedEffect(Unit) { snapshotFlow { Triple(choice, target, pending.toList()) }.drop(1).collect { DataClient.takeBack(box) } }
    val starting = busy || box in DataClient.starting
    var minute by remember { mutableStateOf(0) } // it grows too old while the page is open
    LaunchedEffect(wait) { while (wait != null) { kotlinx.coroutines.delay(60_000); minute++ } }
    val goes = remember(wait, minute, DataClient.conn, DataClient.features) { DataClient.goesByItself(box) }
    // the thread is there: it opens, unless it was made while this page was not open (it is in the list then); a refusal is said whenever the page is opened
    LaunchedEffect(Unit) { snapshotFlow { DataClient.startEnd }.collectIndexed { i, _ -> DataClient.startSeen(box)?.let { if (it.thread.isEmpty()) err = it.refusal else if (i > 0) created(it.thread) } } }
    var pickRun by remember { mutableStateOf(false) }
    // the box is ready to type in as the screen opens (the keyboard comes up with it), as the desktop's composer is
    val focus = remember { androidx.compose.ui.focus.FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    val chosen = owner?.newOn?.firstOrNull { it.value == target }
    val where = if (owner != null && owner.runsOn.isNotEmpty() && (chosen == null || chosen == owner.newOn.firstOrNull())) {
        SidebarText.machineLine(owner.runsOn, local = '~' !in (owner.newOn.firstOrNull()?.value ?: owner.id))
    } else chosen?.takeIf { owner!!.newOn.size > 1 || owner.mark != null }?.line ?: ""   // "New thread on desktop", "Wait for desktop"
    if (pickRun && owner != null) ActionSheet(title, owner.newOn, { it.label }, { it.displayLabel }, { pickRun = false }) { target = it.value }
    LaunchedEffect(choice) { if (DataClient.has("picker")) runCatching { DataClient.picker(null, choice) }.onSuccess { chip = it.chip; approval = it.approval } }
    if (picking) PickerSheet(null, choice, { choice = it }, pickAt) { picking = false; pickAt = "" }
    val chrome = CompactChrome.of(androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp, WindowInsets.isImeVisible)
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val pendingVideos = remember { mutableStateListOf<android.net.Uri>() }
    val photoTools = rememberPhotoTools(pending, { err = it }, "new", trackJob = { DataClient.trackUpload(box, it) }, onVideos = { vids -> for (v in vids) if (pending.size + pendingVideos.size < 4) { DataClient.takeBack(box); pendingVideos.add(v) } })
    val startOrEdit: @Composable (Modifier) -> Unit = { btnMod ->
        if (goes && !starting) DBtn(Msg.queue_edit, false, modifier = btnMod.testTag("new.edit")) { DataClient.takeBack(box); runCatching { focus.requestFocus() } }
        else DBtn(if (starting) Msg.state_starting else Msg.android_start, true, !starting && !DataClient.hasActiveUploads(box), btnMod.testTag("new.start")) {
            err = ""
            if (pendingVideos.isEmpty()) DataClient.start(box, target, choice, pending.toList())
            else {
                // Start owns the words and attachments at the press, even through a slow upload.
                val words = text; val pictures = pending.toList(); val videos = pendingVideos.toList()
                DataClient.takeBack(box); busy = true; scope.launch {
                try {
                    val t = DataClient.createThread(target, "", choice, emptyList(), box)
                    val uploaded = mutableListOf<DAttachedFile>()
                    for (u in videos) { uploaded.add(DataClient.attachFile(ctx, t.id, u)) }
                    DataClient.send(t.id, words, pictures, files = uploaded); DataClient.boxSent(box, words)
                    created(t.id)
                } catch (e: Exception) { err = e.message ?: ""; busy = false }
            } }
        }
    }
    Column(Modifier.fillMaxSize()) {
        DBar(if (project == DataClient.CHATS) Msg.chats_new else Msg.android_thread_new_title(title), back, showDivider = chrome.showBarDivider)
        Column(
            Modifier.weight(1f).padding(
                horizontal = 12.dp,
                vertical = if (chrome.tightIme) 0.dp else if (chrome.compactIme) 4.dp else 12.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(if (chrome.compactIme) 4.dp else 8.dp),
        ) {
            if (!chrome.compactIme && where.isNotEmpty()) DMono(where + if ((owner?.newOn?.size ?: 0) > 1) " ▾" else "", dfaint, 11, Modifier.testTag("new.where").clickable(enabled = (owner?.newOn?.size ?: 0) > 1) { pickRun = true })
            // Keep DField at one composition site across IME transitions so auto-focus never drops when compact landscape inlines Start.
            Row(
                Modifier.fillMaxWidth().let { m -> if (chrome.inlineComposer) m else m.weight(1f, fill = false) },
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                DField(
                    text,
                    { DataClient.typedNew(box, text, it, starting); text = it },
                    Msg.android_thread_new_hint,
                    Modifier.weight(1f)
                        .let { m ->
                            if (chrome.tightIme) m.heightIn(min = 48.dp, max = 48.dp)
                            else if (chrome.compactIme) m.heightIn(min = 48.dp, max = 72.dp)
                            else m.heightIn(min = if (chrome.compactHeight) 48.dp else 120.dp)
                        }
                        .focusRequester(focus)
                        .testTag("new.text"),
                    chrome.newThreadMaxLines,
                    dcs.primary,
                    // Never toggle singleLine with imeUp: changing ImeOptions while focused restarts input and reopens the IME on Back.
                    single = chrome.composerSingleLine,
                )
                if (chrome.inlineComposer) {
                    startOrEdit(Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).height(48.dp))
                }
            }
            if (chrome.showSecondaryComposerChrome) {
                if (err.isNotEmpty()) Text(streamed(Tr.t(err)), color = dcs.error, fontFamily = BpMono, fontSize = 12.sp)
                else if (wait != null && !starting) DMono(if (goes) Msg.action_state_reserved else Msg.surface_not_sent, if (goes) dcs.onSurfaceVariant else dcs.error, 12, Modifier.testTag("new.wait"))
            }
            if (!chrome.inlineComposer) {
                PendingPics(pending, "new")
                if (pendingVideos.isNotEmpty()) Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    pendingVideos.toList().forEach { u -> PendingVideoThumb(u) { pendingVideos.remove(u) } }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (DataClient.has("picker")) ModelChip(chip.ifEmpty { " " }, "new.model", Modifier.weight(1f), provider = choice.provider ?: "") { picking = true } else Spacer(Modifier.weight(1f))
                    PhotoToolsButtons(photoTools)
                    startOrEdit(Modifier)
                }
                if (approval.isNotEmpty()) DMono(Msg.native_thread_permissions_current(Tr.t(approval)), dfaint, 11, Modifier.testTag("new.approval").clickable { pickAt = DECK_MORE; picking = true })
            }
        }
    }
}

@Composable private fun MessageFile(file: DAttachedFile, thread: String) {
    if (VideoMedia.isVideoName(file.name)) VideoChip(file, Modifier.padding(bottom = 4.dp).testTag("thread.entry.video"), thread)
    else FileChip(file.name, Modifier.padding(bottom = 4.dp).testTag("thread.entry.file"))
    FileActions(file, thread)
}

@Composable private fun Pic(b: ByteArray, size: Int) {
    AnimatedPic(b, Modifier.heightIn(max = size.dp).widthIn(max = (size * 1.5).toInt().dp).clip(RoundedCornerShape(8.dp)).border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(8.dp)), maxSidePx = PictureDecode.PREVIEW)
}
@Composable private fun PicZoomable(bytes: ByteArray, size: Int, zoom: Boolean) {
    var full by remember(bytes) { mutableStateOf(false) }
    Box(if (zoom) Modifier.clickable { full = true }.testTag("thread.image") else Modifier) { Pic(bytes, size) }
    if (zoom) PictureCopy(bytes)
    if (full) ZoomPicDialog({ full = false }, { PictureCopy(bytes) }) { m, close -> ZoomPic(bytes, m, close) }
}
@Composable private fun PicById(id: String, size: Int, zoom: Boolean = false) {
    var b by remember(id) { mutableStateOf(DataClient.pictureKept(id)) }
    LaunchedEffect(id) { if (b == null) untilThere(snapshotFlow { DataClient.conn == DataClient.Conn.ONLINE }) { DataClient.picture(id) }.collect { b = it } }
    val bytes = b
    if (bytes == null) { Box(Modifier.size(size.dp, (size / 2).dp).background(dcs.surfaceVariant)); return }
    PicZoomable(bytes, size, zoom)
}
@Composable internal fun PicByReply(entry: String, path: String, size: Int, thread: String? = null) {
    val owner = DataClient.link
    var picture by remember(owner, thread, entry, path) { mutableStateOf<DataClient.ReplyPicture?>(null) }
    var failed by remember(owner, thread, entry, path) { mutableStateOf(false) }
    // still being made: asked again after a while, only while this row is drawn and the app is in front
    var waiting by remember(owner, thread, entry, path) { mutableStateOf(false) }
    val life = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(owner, thread, entry, path, DataClient.conn) {
        if (picture != null || DataClient.conn != DataClient.Conn.ONLINE) return@LaunchedEffect
        var tries = 0
        life.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.STARTED) {
            while (picture == null) {
                val pending = try { picture = DataClient.replyImage(entry, path, thread); false } catch (_: DataClient.PicturePending) { true }
                waiting = pending; failed = !pending && picture == null
                if (!pending) break
                kotlinx.coroutines.delay(pictureAgainMs(tries++))
            }
        }
    }
    val p = picture
    when {
        p != null -> Column {
            if (p.live) DMono(Msg.history_file_tip, dcs.onSurfaceVariant, 12)
            PicZoomable(p.bytes, size, zoom = true)
        }
        waiting -> Column(Modifier.widthIn(min = 220.dp).heightIn(min = 72.dp).border(1.dp, dcs.outlineVariant).background(dcs.surfaceVariant).padding(12.dp).testTag("picture.waiting"), verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically)) {
            DText(Msg.image_pending, dcs.onSurface, 13)
            DMono(path.substringAfterLast('/').substringAfterLast('\\'), dcs.onSurfaceVariant, 11)
        }
        failed -> DText(Msg.image_missing(path.substringAfterLast('/').substringAfterLast('\\')), dcs.onSurfaceVariant, 13)
        else -> Box(Modifier.size(size.dp, (size / 2).dp).background(dcs.surfaceVariant))
    }
}

// ---- improvements (the same as iOS's): a GitHub issue draft opens in the browser, or the text starts a thread on the hub
@Composable
private fun ImproveScreen(back: () -> Unit) {
    val scope = rememberCoroutineScope(); val ctx = androidx.compose.ui.platform.LocalContext.current
    val box = remember { DataClient.box("improve") }
    var text by remember { mutableStateOf(DataClient.draft(box)) }; var sent by remember { mutableStateOf("") }
    // where it goes: the hub searches every machine's projects and says the last one chosen (improvements.projects); a pick is remembered there
    var project by remember { mutableStateOf("") }; var q by remember { mutableStateOf("") }; var rows by remember { mutableStateOf(listOf<org.json.JSONObject>()) }
    LaunchedEffect(q, DataClient.conn) {
        if (DataClient.conn != DataClient.Conn.ONLINE) return@LaunchedEffect
        kotlinx.coroutines.delay(if (q.isEmpty()) 0 else 250)
        runCatching { DataClient.call("improvements.projects", org.json.JSONObject().put("q", q)) }.onSuccess { r ->
            val a = r.optJSONArray("projects"); rows = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }
            if (project.isEmpty()) project = r.optString("project").ifEmpty { rows.firstOrNull()?.optString("id") ?: "" }
        }
    }
    Column(Modifier.fillMaxSize()) {
        DBar(Msg.android_improve, back)
        Column(Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (sent.isNotEmpty()) DMono(Tr.t(sent), dcs.primary, 12, Modifier.testTag("improve.sent"))
            DMono(Msg.android_improve_ask)
            DField(text, { text = it; DataClient.setDraft(box, it) }, "", Modifier.testTag("improve.text"), 8)
            DText(Msg.android_improve_note, dcs.onSurfaceVariant, 12)
            DBtn(Msg.android_improve_github, false, text.isNotBlank(), Modifier.testTag("improve.github")) {
                val title = text.lineSequence().firstOrNull().orEmpty().take(80)
                val u = android.net.Uri.parse("https://github.com/BackplaneWorks/Backplane/issues/new").buildUpon().appendQueryParameter("title", title)
                    .appendQueryParameter("body", text + "\n\n---\nBackplane Android ${BuildConfig.VERSION_NAME}, Android ${android.os.Build.VERSION.RELEASE}").build()
                ctx.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, u))
            }
            if (DataClient.projects.isNotEmpty() || rows.isNotEmpty()) {
                DLine(); DMono(Msg.android_project_head)
                DField(q, { q = it }, Msg.android_improve_search, Modifier.testTag("improve.search"), 1)
                if (rows.isEmpty()) DMono(Msg.android_improve_nomatch, dcs.onSurfaceVariant, 12)
                rows.take(12).forEach { p -> val id = p.optString("id"); val short = p.optString("short")
                    DMono((if (id == project) "● " else "○ ") + p.optString("title") + (if (short.isEmpty()) "" else " · $short"), dcs.onSurface, 13,
                        Modifier.fillMaxWidth().testTag("improve.project.$id").clickable {
                            project = id
                            scope.launch { runCatching { DataClient.call("improvements.project", org.json.JSONObject().put("project", id)) } }
                        }.heightIn(min = 48.dp).wrapContentHeight())
                }
                DBtn(Msg.android_improve_thread, true, text.isNotBlank() && DataClient.conn == DataClient.Conn.ONLINE && project.isNotEmpty(), Modifier.testTag("improve.thread")) {
                    scope.launch { runCatching { DataClient.createThread(project, "Improvement idea for this app:\n\n$text") }.onSuccess { sent = Msg.android_improve_sent; text = ""; DataClient.setDraft(box, "") }.onFailure { sent = it.message ?: "" } }
                }
            }
        }
    }
}

/** The review bar (#1305): while the thread is read-only, why, and Allow edits; just after the person switched it off, Read-only again. The hub's words. */
@Composable
internal fun ReviewBar(r: DReviewBar, enabled: Boolean, press: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).clip(dShapeCard).border(BorderStroke(1.dp, if (r.on) dwarn else dcs.outlineVariant), dShapeCard).background(dcs.surfaceVariant).padding(horizontal = 10.dp, vertical = 6.dp).testTag("thread.review"),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        DMono(Tr.t(r.text), if (r.on) dcs.onSurface else dcs.onSurfaceVariant, 12, Modifier.weight(1f).testTag("thread.review.text"), lines = 3)
        DBtn(Tr.t(r.button), false, enabled, Modifier.testTag("thread.review.button")) { press() }
    }
}

/** Proactive banner shown when the hub has zero AI providers configured or signed in. */
@Composable
internal fun NoProviderBanner(onOpenAccounts: () -> Unit) {
    val n = DataClient.noProvider ?: return
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp).clip(dShapeCard).border(BorderStroke(1.dp, dwarn), dShapeCard).background(dcs.surfaceVariant).padding(horizontal = 10.dp, vertical = 8.dp).testTag("provider.notice"),
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        DText(Tr.t(n.head), dcs.onSurface, 14, bold = true, lines = 1)
        if (n.text.isNotEmpty()) DText(Tr.t(n.text), dcs.onSurfaceVariant, 13, lines = 3)
        DBtn(if (n.button.isNotEmpty()) Tr.t(n.button) else Msg.provider_notice_button, true, modifier = Modifier.testTag("provider.notice.button")) { onOpenAccounts() }
    }
}

/** A buy thread's Order card: the steps, the hub's line, the total and what it covers about customs, Re-quote when stale/unavailable, Cancel (with confirmation), and Buy now (the hub's link, opened in the browser). */
@Composable
private fun OrderCard(thread: String, o: DataClient.Order, cancelling: Boolean, onRequote: (String) -> Unit, onCancel: () -> Unit) {
    var folded by remember(thread, o) { mutableStateOf(false) }
    var confirmCancel by remember(thread) { mutableStateOf(false) }
    LaunchedEffect(o.cancelNeedsConfirm) { if (!o.cancelNeedsConfirm) confirmCancel = false }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    if (confirmCancel) {
        AlertDialog(
            shape = dShapeDialog,
            onDismissRequest = { confirmCancel = false },
            title = { Text(Msg.order_cancel_ask) },
            text = { Text(Msg.order_cancel_note, fontSize = 13.sp) },
            confirmButton = { TextButton({ confirmCancel = false; onCancel() }, Modifier.testTag("thread.order.cancel.yes")) { Text(Msg.order_cancel_confirm, color = dcs.error) } },
            dismissButton = { TextButton({ confirmCancel = false }, Modifier.testTag("thread.order.cancel.no")) { Text(Msg.order_cancel_keep) } }
        )
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).clip(dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).background(dcs.surfaceVariant).padding(10.dp).testTag("thread.order"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(Modifier.weight(1f).clickable { folded = !folded }.padding(vertical = 6.dp).testTag("thread.order.fold"), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(streamed(if (o.name.isEmpty()) Msg.android_order_head else Msg.android_order_named(o.name)), Modifier.weight(1f), maxLines = 1, color = dcs.onSurface)
                if (folded && o.total.isNotEmpty()) DMono(o.total, dcs.onSurface, 12, bold = true)
                DMono(if (folded) Msg.gpui_c_term_expand else Msg.gpui_c_term_collapse, dcs.primary, 12)
            }
            if (!folded && DataClient.has("orderCancel") && o.canCancelOrDismiss) {
                DMono(
                    if (o.cancellable) Msg.common_cancel else Msg.approval_dismiss,
                    if (cancelling) dfaint else dcs.onSurfaceVariant,
                    11,
                    Modifier.clickable(enabled = !cancelling) { if (o.cancelNeedsConfirm) confirmCancel = true else onCancel() }.padding(horizontal = 4.dp, vertical = 6.dp).testTag("thread.order.cancel")
                )
            }
        }
        if (!folded) Column(Modifier.fillMaxWidth().heightIn(max = 220.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                o.steps.forEachIndexed { i, s ->
                    if (i > 0) DMono("›", dcs.outlineVariant, 11)
                    val sl = Tr.t(s.label); when (s.mark) { "done" -> DMono("✓ $sl", dcs.onSurfaceVariant, 11); "on" -> DMono(sl, dcs.primary, 11, bold = true); else -> DMono(sl, dcs.outlineVariant, 11) }
                }
            }
            DMono(Tr.t(o.line), if (o.stale && !o.waiting) dwarn else if (o.waiting) dcs.onSurfaceVariant else dcs.onSurface, 12, lines = 4) // the card's words wrap, as on iOS and in the window
            if (o.total.isNotEmpty()) DMono(o.total, dcs.onSurface, 14, bold = true)
            if (o.customs.isNotEmpty()) DMono(Tr.t(o.customs), dcs.onSurfaceVariant, 11, Modifier.testTag("thread.order.customs"), lines = 4)
            if (o.leadDays > 0) DMono(Msg.order_lead_days(o.leadDays), dcs.onSurfaceVariant, 11, Modifier.testTag("thread.order.lead"))
            if (o.estimateWarnings.isNotEmpty()) DMono(Msg.order_estimate_warnings(o.estimateWarnings), dwarn, 11, Modifier.testTag("thread.order.warnings"), lines = 4)
            // every board's specs before Buy now (the hub's words: layers, finish in words, quantity, assembly)
            o.specs.forEach { b ->
                Column(Modifier.fillMaxWidth().testTag("thread.order.specs"), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    if (b.name.isNotEmpty()) DMono(b.name, dcs.onSurface, 12, bold = true)
                    b.rows.forEach { (l, v) -> Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) { DMono(Tr.t(l), dcs.onSurfaceVariant, 11, Modifier.width(120.dp), lines = 2); DMono(Tr.t(v), dcs.onSurface, 11, lines = 2) } }
                }
            }
            val acts = o.actions()
            if (acts.isNotEmpty()) {
                Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    acts.forEach { (kind, primary) ->
                        when (kind) {
                            "requote" -> DBtn(Msg.gpui_order_requote, primary, modifier = Modifier.testTag("thread.order.requote")) { onRequote(o.requotePrompt()) }
                            "pay" -> DBtn(Tr.t(o.label.ifEmpty { "Buy now" }), primary, modifier = Modifier.testTag("thread.order.pay")) {
                                runCatching { ctx.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(o.pay))) }
                            }
                        }
                    }
                }
            }
        }
    }
}

/** A row's kind, with the linked machine it is on when it is another machine's (the hub's `mark.short`) */
fun onMachine(kind: String, mark: String): String = if (mark.isEmpty()) kind else "$kind · $mark"

/** Infinite context: the thread's memory line in the usage sheet, in the hub's words (`thread.memory`). */
@Composable fun MemoryBar(m: DMemory) {
    val tone = when (m.state) { "held" -> dwarn; "caught" -> dok; else -> dcs.primary }
    Row(Modifier.fillMaxWidth().testTag("thread.memory"), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.width(48.dp).height(4.dp).background(dcs.outlineVariant)) { Box(Modifier.fillMaxHeight().fillMaxWidth(m.fill).background(tone)) }
        DMono(Tr.t(m.line), dcs.onSurfaceVariant, 11, Modifier.weight(1f, fill = false))
        DMono(Tr.t(m.status), if (m.state == "held") dwarn else dfaint, 11)
    }
}

@Composable
private fun StreamerBadge(title: String, busy: Boolean) {
    val density = androidx.compose.ui.platform.LocalDensity.current
    val width = androidx.compose.ui.platform.LocalConfiguration.current.screenWidthDp.dp
    val measurer = androidx.compose.ui.text.rememberTextMeasurer()
    val titlePx = measurer.measure(title, style = TextStyle(fontFamily = BpUi, fontSize = 16.sp,
        fontWeight = FontWeight.SemiBold), maxLines = 1).size.width
    val labelPx = measurer.measure(Msg.gpui_streamer_mode, style = TextStyle(fontFamily = BpUi,
        fontSize = 11.sp), maxLines = 1).size.width
    // Reserve space for navigation, trailing actions and the badge icon and padding.
    val chrome = if (busy) 252.dp else 164.dp
    val compact = density.fontScale > 1.2f || width < 360.dp ||
        with(density) { (titlePx + labelPx).toDp() + chrome > width }
    TextButton(onClick = { DataClient.setStreamer(false) }, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).testTag("streamer.off")) {
        Row(Modifier.border(1.dp, dwarn, CircleShape).background(dwarn.copy(alpha = 0.1f), CircleShape)
            .padding(horizontal = 9.dp, vertical = 5.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.Sensors, Msg.gpui_streamer_off, Modifier.size(16.dp), tint = dwarn)
            if (!compact) Text(Msg.gpui_streamer_mode, Modifier.padding(start = 5.dp), color = dwarn,
                fontFamily = BpUi, fontSize = 11.sp, maxLines = 1)
        }
    }
}

internal fun streamerInventory(ids: org.json.JSONObject): StreamerMask {
    val slots = mutableMapOf<String, String>()
    val accounts = mutableSetOf<String>()
    val words = buildList<Pair<String, String>> {
        fun slot(name: String, label: String, group: Boolean = false) {
            val key = name.lowercase()
            if (key.isEmpty()) return
            slots[key] = label
            if (key.length >= 3 && key !in StreamerCommon.projects && !(group && key in StreamerCommon.groups)) add(name to label)
        }
        fun addNames(key: String, alias: (Int) -> String) {
            val list = ids.getJSONArray(key)
            for (i in 0 until list.length()) {
                val name = list.getString(i)
                if (key == "labels") accounts.add(name)
                if (key == "groups") { slot(name, alias(i + 1), true); continue }
                if (key == "names" && (name.length < 3 || name.lowercase() in StreamerCommon.hosts)) continue
                if (key == "users" && name.length < 4) continue
                if (key in listOf("emails", "labels") && '@' in name) {
                    val local = name.substringBefore('@')
                    if (local.length >= 4 && local.lowercase() !in StreamerCommon.locals) add(local to "user")
                }
                add(name to if (key == "names" && ' ' in name) "•••" else alias(i + 1))
            }
        }
        addNames("names") { "machine" }
        addNames("users") { "user" }
        addNames("emails") { "•••@•••" }
        addNames("homes") { "~" }
        addNames("labels") { Msg.gpui_streamer_account(it) }
        addNames("groups") { Msg.gpui_streamer_group(it) }
        val list = ids.getJSONArray("projects")
        for (i in 0 until list.length()) {
            val project = list.getJSONObject(i)
            val alias = Msg.gpui_streamer_project(i + 1)
            slot(project.getString("title"), alias)
            slot(project.getString("folder"), alias)
        }
    }
    return StreamerMask(words, slots, accounts)
}

@Composable
internal fun StreamerCover(code: Boolean = false, content: @Composable () -> Unit) {
    if (!DataClient.streamer) { content(); return }
    var revealed by remember { mutableStateOf(false) }
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        if (revealed) content()
        else if (code) Text(Msg.gpui_streamer_qr, color = dcs.onSurfaceVariant, fontFamily = BpUi)
        else Icon(Icons.Default.Lock, null, tint = dwarn)
        TextButton(onClick = { revealed = !revealed }) {
            Text(if (revealed) Msg.gpui_streamer_conceal else Msg.gpui_streamer_reveal, fontFamily = BpUi)
        }
    }
}
