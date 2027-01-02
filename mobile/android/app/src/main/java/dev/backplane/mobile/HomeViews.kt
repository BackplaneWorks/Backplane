package dev.backplane.mobile

import androidx.activity.compose.BackHandler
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
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.material.icons.outlined.Settings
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

// Home: what needs the person first, each request answered where it stands; then what runs; then the hub's other lists. Projects and the crew are one press away in the
// switch at the top. The uberbot, search and New stay at the bottom, under the thumb. The hub decides what is in each list and its order.

/** The three lists of home, by the hub's names for them. */
private enum class HomeTab(val pane: String) { INBOX("focus"), BENCH("projects"), CREW("crew") }
/** The project page open over the home list, with the hub it belongs to (DataClient.usingKey): it outlives HomeScreen while a thread opened from it
 *  is in front, so Back lands on the page again; a page of another hub is not shown. The row only gives the page its key and title. */
internal var homeSecPage by mutableStateOf<Pair<String, DSecRow>?>(null)
/** The home tab on show, kept the same way: Back from a thread or a project page lands on the tab it was opened from. */
private val homeTab = mutableStateOf(HomeTab.INBOX)

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun HomeScreen(open: (String) -> Unit, settings: () -> Unit, hub: () -> Unit, addProject: () -> Unit, newThread: (String) -> Unit, openSwarm: (String) -> Unit, openViewer: (String, String) -> Unit = { _, _ -> }, onFocus: () -> Unit = {}, openRoom: (DataClient.Room) -> Unit) {
    var q by remember { mutableStateOf("") }
    var searchOpen by remember { mutableStateOf(false) }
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
    if (sectioned) KitPage {
        HomePage(
            tab, { tab = it }, q, { q = it }, searchOpen, { searchOpen = it; if (!it) q = "" }, listState, partition, asks, uberBot, { botNeeds(it) }, workAll, { workAll = it },
            HomeDoor(open, settings, hub, addProject, newThread, openSwarm, onFocus, openRoom, termsOpen, page = { showSec(it) }, pageMenu = { secMenu = it }, rename = { secRename = it }, botMenu = { botDelete = it }, roomMenu = { roomDelete = it }),
        )
    } else Column(Modifier.fillMaxSize().background(dcs.surfaceVariant)) {
        // the title is the one machine and hub switcher: it says what the lists show, and its menu changes that, moves to another hub or adds one
        DBar(DataClient.chips.firstOrNull { it.on }?.displayLabel ?: DataClient.hubName.ifEmpty { "Backplane" }, null, { dismiss ->
            HomeHubItems(dismiss, termsOpen)
        }) {
            // the one create control, from every tab
            Box {
                var creating by remember { mutableStateOf(false) }
                IconButton(onClick = { creating = true }, modifier = Modifier.testTag("home.new")) { Icon(Icons.Default.Add, Msg.project_create_group, tint = dcs.primary) }
                DropdownMenu(creating, { creating = false }, Modifier.testTag("home.new.menu")) {
                    HomeNewItems({ creating = false }, newThread, addProject)
                }
            }
            FocusToolbarButton(onOpen = onFocus)
            IconButton(onClick = settings, modifier = Modifier.testTag("home.settings")) { Icon(Icons.Default.Settings, Msg.palette_settings, tint = dcs.onSurfaceVariant) }
        }
        ConnBanner(hub, settings)
        NoProviderBanner { DataClient.openAccounts = true }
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
    }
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
internal fun MarkText(m: DMark?, tag: String = "") { if (m != null) { DMono(m.short + if (m.away) " · " + Msg.android_away else "", dfaint, 11, Modifier.testTag(tag)); Spacer(Modifier.width(6.dp)) } }

@Composable
internal fun ThreadRowPublic(t: DThread, onClick: () -> Unit) = ThreadRow(t, onClick, flat = true)
@Composable
private fun TreeRow(r: ThreadGroups.Node, openSet: Set<String>, setOpen: (Set<String>) -> Unit, open: (String) -> Unit) {
    val on = r.t.id in openSet
    ThreadRow(r.t, { open(r.t.id) }, r.depth, r.kids, on) { setOpen(if (on) openSet - r.t.id else openSet + r.t.id) }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ThreadRow(t: DThread, onClick: () -> Unit, depth: Int = 0, kids: Int = 0, open: Boolean = false, flat: Boolean = false, toggle: () -> Unit = {}) {
    var menu by remember { mutableStateOf(false) }
    ThreadMenus(t, menu, { menu = false })
    // a subagent or subthread sits one step in under its parent; a parent's chevron (left of its dot, where the project's is) shows or hides its children
    LaunchedEffect(t.id) { DataClient.prefetch(t.id) } // read ahead while it shows (the iOS app's onAppear)
    Row(Modifier.fillMaxWidth()
        // the finger going down reads it again: by the tap's end the thread is usually here (the person: the phone must be fast, 09-26, 11-05)
        .pointerInput(t.id) { awaitEachGesture { awaitFirstDown(requireUnconsumed = false); DataClient.prefetch(t.id, touch = true) } }
        .combinedClickable(onClick = onClick, onLongClick = { menu = true }).padding(start = (8 + 16 * depth.coerceAtMost(4)).dp, end = 12.dp).alpha(if (t.mark?.away == true) .5f else if (t.settled) .55f else 1f).testTag("row.${t.id}"), verticalAlignment = Alignment.Top) {
        // a list with no parents and children keeps no room for their chevron
        Box(Modifier.width(if (flat) 8.dp else 22.dp).height(36.dp).then(if (kids > 0) Modifier.clickable(onClick = toggle).testTag("row.kids.${t.id}") else Modifier), contentAlignment = Alignment.Center) {
            if (kids > 0) Icon(if (open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, if (open) Msg.android_kids_hide(kids) else Msg.android_kids_show(kids), tint = Kit.dim, modifier = Modifier.size(16.dp))
        }
        Box(Modifier.padding(top = 16.dp)) { StatusDot(t) }
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (t.pinned) { Icon(Icons.Default.PushPin, Msg.tools_pinned, tint = Kit.accent, modifier = Modifier.size(11.dp)); Spacer(Modifier.width(5.dp)) }
                if (t.provider.isNotEmpty()) { ProviderMark(t.provider, 12.dp); Spacer(Modifier.width(6.dp)) }
                Text(streamed(t.title.ifEmpty { Msg.thread_new }), color = Kit.text, fontSize = 16.sp, fontFamily = BpUi, fontWeight = FontWeight.Medium, maxLines = if (flat) 2 else 1, overflow = TextOverflow.Ellipsis)
            }
            if (t.preview.isNotEmpty()) Text(streamed(t.preview.replace("**", "").replace("`", "")), color = Kit.dim, fontSize = 14.sp, fontFamily = BpUi, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Spacer(Modifier.width(8.dp))
        Row(Modifier.padding(top = 9.dp), verticalAlignment = Alignment.CenterVertically) {
            if (kids > 0 && !open) { DText("$kids", Kit.dim, 13, Modifier.testTag("row.kidcount.${t.id}")); Spacer(Modifier.width(6.dp)) }
            if (t.waiting > 0) { DText("${t.waiting}", Kit.bad, 13, bold = true); Spacer(Modifier.width(6.dp)) }
            MarkText(t.mark, "row.mark.${t.id}")
            DText(dAgo(t.updatedAt), Kit.dim, 13)
        }
    }
}

/** What a press on home does, handed in by the screen that owns the pages. */
private class HomeDoor(
    val open: (String) -> Unit, val settings: () -> Unit, val hub: () -> Unit, val addProject: () -> Unit, val newThread: (String) -> Unit, val openSwarm: (String) -> Unit,
    val focus: () -> Unit, val room: (DataClient.Room) -> Unit, val terms: (String?) -> Unit,
    val page: (DSecRow) -> Unit, val pageMenu: (DSecRow) -> Unit, val rename: (DSection) -> Unit, val botMenu: (DataClient.Bot) -> Unit, val roomMenu: (DataClient.Room) -> Unit,
)

/** The title's menu: whose work the lists show, another hub, a new one, the terminals. */
@Composable
private fun HomeHubItems(dismiss: () -> Unit, termsOpen: (String?) -> Unit) {
    MachineItems(dismiss)
    if (DataClient.links.size > 1) MenuHead(Msg.machines_switch_hub)
    DataClient.links.drop(1).mapNotNull { Pairing.key(it) }.forEach { k -> DropdownMenuItem({ Text(streamed(DataClient.hubLabel(k)), fontFamily = BpMono) }, { dismiss(); DataClient.useHub(k) }, Modifier.testTag("home.hub.use.$k")) }
    DropdownMenuItem({ Text(Msg.machines_switch_add, fontFamily = BpUi) }, { dismiss(); DataClient.pairingError = ""; DataClient.adding = true }, Modifier.testTag("home.hub.add"))
    if (termsOn()) DropdownMenuItem({ Text(Msg.android_terminals, fontFamily = BpUi) }, { dismiss(); termsOpen(null) }, Modifier.testTag("home.hub.terms"))
}
/** What can be made, from every tab. */
@Composable
private fun HomeNewItems(dismiss: () -> Unit, newThread: (String) -> Unit, addProject: () -> Unit) {
    DataClient.projects.firstOrNull { it.id != DataClient.CHATS }?.let { p -> DropdownMenuItem({ Text(Msg.thread_new, fontFamily = BpUi) }, { dismiss(); newThread(p.id) }, Modifier.testTag("home.new.thread")) }
    DropdownMenuItem({ Text(Msg.project_create_menu, fontFamily = BpUi) }, { dismiss(); addProject() }, Modifier.testTag("home.new.project"))
    DropdownMenuItem({ Text(Msg.chats_new_noproject, fontFamily = BpUi) }, { dismiss(); newThread(DataClient.CHATS) }, Modifier.testTag("home.new.chat"))
}

/** A request the hub says can be answered (feature glance, `glance.get`): its words, and whether one press may allow it (`quick` and a low risk). */
internal data class HomeAsk(val id: String, val thread: String, val kind: String, val text: String, val quick: String, val risk: String) {
    val approval get() = kind == "approval"
    val oneTap get() = approval && quick.isNotEmpty() && risk == "low"
    val words get() = quick.ifEmpty { text }
    companion object {
        /** By thread: the oldest request of each, as the hub lists them. */
        fun of(glance: org.json.JSONObject): Map<String, HomeAsk> {
            val a = glance.optJSONArray("asks") ?: return emptyMap()
            return (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { o ->
                HomeAsk(o.optString("id"), o.optString("thread"), o.optString("kind"), o.optString("text"), if (o.isNull("quick")) "" else o.optString("quick"), o.optString("risk", "high"))
            }.filter { it.id.isNotEmpty() && it.thread.isNotEmpty() }.reversed().associateBy { it.thread }
        }
    }
}

private const val NEXT_ASK_MS = 900L
/** Requests shown before "more": what runs then starts on the first screen. */
private const val NEEDS_ROWS = 2

@Composable
private fun HomePage(
    tab: HomeTab, setTab: (HomeTab) -> Unit, q: String, setQ: (String) -> Unit, searching: Boolean, search: (Boolean) -> Unit, listState: androidx.compose.foundation.lazy.LazyListState,
    partition: MobilePartition, asks: FocusAsks, bub: DataClient.Bot?, botNeeds: (DataClient.Bot) -> Boolean, workAll: Set<String>, setWorkAll: (Set<String>) -> Unit, door: HomeDoor,
) {
    val scope = rememberCoroutineScope()
    var execFocus by remember { mutableIntStateOf(0) } // what waits in Executive Focus; 0 while it is off
    LaunchedEffect(DataClient.conn) {
        runCatching {
            val reply = DataClient.call("focus.get"); val o = reply.optJSONObject("result") ?: reply
            execFocus = if (o.optBoolean("enabled", false)) o.optInt("pendingCount", 0) else 0
        }
    }
    val needs = partition.inbox.firstOrNull { it.id == "needs" }
    var requests by remember(DataClient.usingKey) { mutableStateOf(emptyMap<String, HomeAsk>()) }
    suspend fun readRequests() {
        if (!DataClient.has("glance") || DataClient.conn != DataClient.Conn.ONLINE) return
        if (needs?.rows.isNullOrEmpty()) { requests = emptyMap(); return }
        runCatching { HomeAsk.of(DataClient.call("glance.get")) }.onSuccess { requests = it }
    }
    LaunchedEffect(DataClient.usingKey, DataClient.conn, needs?.rows?.map { it.id to it.ago.isEmpty() }, needs?.rows?.map { it.detail }) { readRequests() }
    var allNeeds by remember { mutableStateOf(false) }

    val side = { id: String -> DataClient.sideTabs.firstOrNull { it.id == id } }
    val needCount = partition.focusBadge(side("focus")?.takeIf { it.tone == "bad" }?.count)
    val running = partition.inbox.firstOrNull { it.id == "running" }?.let { maxOf(it.count, it.rows.size) } ?: 0
    val bots = DataClient.bots.filter { !it.uber && it.thread.isNotEmpty() }
    val crewAsks = maxOf(side("crew")?.count ?: 0, DataClient.bots.count { b -> b.thread.isNotEmpty() && (DataClient.threads.firstOrNull { it.id == b.thread }?.waiting ?: 0) > 0 })
    val order = DataClient.sideTabs.mapNotNull { s -> HomeTab.entries.firstOrNull { it.pane == s.id } }.let { got -> (got + HomeTab.entries).distinct() }
    val parts = order.map { p ->
        val word = side(p.pane)?.title?.takeIf { it.isNotEmpty() }?.let { Tr.t(it) }
        when (p) {
            HomeTab.INBOX -> KitPart(p.pane, word ?: Msg.mobile_tab_focus, if (tab == p) 0 else needCount)
            HomeTab.BENCH -> KitPart(p.pane, word ?: Msg.mobile_tab_projects)
            HomeTab.CREW -> KitPart(p.pane, word ?: Msg.mobile_tab_crew, crewAsks)
        }
    }

    Column(Modifier.fillMaxSize().background(Kit.ground)) {
        if (searching && DataClient.has("search")) HomeSearchBar(q, setQ) { search(false) } else HomeTop(door)
        ConnBanner(door.hub, door.settings)
        NoProviderBanner { DataClient.openAccounts = true }
        if (searching && q.isNotBlank()) { Box(Modifier.weight(1f)) { SearchResults(q, door.open) }; return@Column }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            val feed = KitFeed()
            if (tab == HomeTab.INBOX) feed.item("home.title") {
                HomeTitle(needCount, running) { val at = feed.indexOf("sec:running"); if (at >= 0) scope.launch { listState.animateScrollToItem(at) } }
            }
            feed.item("home.scope") {
                KitSwitch(parts, tab.pane, "home.scope", Modifier.padding(horizontal = Kit.side).padding(top = Kit.tight, bottom = Kit.medium),
                    move = { from, to -> DataClient.sidebarAct("tabs-order", order.map { it.pane }.toMutableList().apply { add(to, removeAt(from)) }.joinToString(",")) },
                ) { id -> HomeTab.entries.firstOrNull { it.pane == id }?.let { setTab(it); scope.launch { listState.scrollToItem(0) } } }
            }
            when (tab) {
                HomeTab.INBOX -> {
                    if (execFocus > 0) feed.item("focus.exec") { FocusHomeCard(pending = execFocus, onOpen = door.focus) }
                    feed.inbox(if (partition.inboxEmpty) quietInbox(partition.inbox) else partition.inbox, door, if (partition.inboxEmpty) FocusAsks(null, emptyList()) else asks, requests, allNeeds, { allNeeds = true }) { ask, allow ->
                        DataClient.call("ask.answer", org.json.JSONObject().put("thread", ask.thread).put("ask", ask.id).put("answer", if (allow) "accept" else "decline").apply { if (ask.quick.isNotEmpty()) put("quick", ask.quick) })
                        DataClient.loadSections(); readRequests()
                    }
                    if (partition.inboxEmpty && execFocus == 0 && quietInbox(partition.inbox).none { it.rows.isNotEmpty() }) {
                        // the title says that nothing waits; the page then offers what was worked on last
                        val owned = DataClient.bots.map { it.thread }.toSet()
                        val last = DataClient.threads.filter { !it.archived && !it.history && it.swarm.isEmpty() && it.id !in owned }.sortedByDescending { it.updatedAt }.take(6)
                        if (last.isEmpty()) feed.group { row("inbox.clear") { InboxAllClearRow(bub, door.open) } }
                        else {
                            feed.item("home.last") { Box(Modifier.padding(horizontal = Kit.side)) { KitHead(Msg.surface_recent) } }
                            feed.group { last.forEach { t -> row("last:${t.id}", 40.dp) { ThreadRow(t, { door.open(t.id) }) } } }
                        }
                    }
                }
                HomeTab.BENCH -> feed.bench(partition.bench, door)
                HomeTab.CREW -> feed.crew(bub, bots, DataClient.Room.crew(DataClient.rooms), botNeeds, workAll, setWorkAll, door)
            }
            LazyColumn(Modifier.fillMaxSize().testTag("home.list"), state = listState, contentPadding = PaddingValues(bottom = 92.dp)) { kitFeed(feed) }
            if (!searching) HomeBar(bub, bub != null && botNeeds(bub), door, { search(true) }, Modifier.align(Alignment.BottomCenter))
            Box(Modifier.align(Alignment.BottomCenter).padding(bottom = if (searching) 0.dp else 72.dp)) { ConnOverlayPill(door.hub) }
        }
    }
}

/** Whose work the lists show, and the way to Settings. */
@Composable
private fun HomeTop(door: HomeDoor) {
    val title = DataClient.chips.firstOrNull { it.on }?.displayLabel ?: DataClient.hubName.ifEmpty { "Backplane" }
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(start = Kit.gutter, end = Kit.tight), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f)) {
            Row(Modifier.clip(dShape).clickable { menu = true }.heightIn(min = Kit.touch).padding(end = Kit.small).testTag("home.hub"), verticalAlignment = Alignment.CenterVertically) {
                BrandMark(DataClient.conn == DataClient.Conn.ONLINE); Spacer(Modifier.width(10.dp))
                Text(streamed(title), Modifier.weight(1f, fill = false), color = Kit.text, fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Icon(Icons.Default.ExpandMore, Msg.machines_switch_hub, tint = Kit.dim, modifier = Modifier.padding(start = 4.dp).size(20.dp))
            }
            DropdownMenu(menu, { menu = false }) { HomeHubItems({ menu = false }, door.terms) }
        }
        if (DataClient.streamer) StreamerBadge(streamed(title), true)
        FocusToolbarButton(onOpen = door.focus)
        IconButton(onClick = door.settings, modifier = Modifier.size(Kit.touch).testTag("home.settings")) { Icon(Icons.Outlined.Settings, Msg.palette_settings, tint = Kit.dim) }
    }
}

@Composable
private fun HomeSearchBar(q: String, setQ: (String) -> Unit, close: () -> Unit) {
    val focus = remember { androidx.compose.ui.focus.FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    BackHandler(onBack = close)
    Row(Modifier.fillMaxWidth().padding(start = Kit.side, end = Kit.tight, top = Kit.tight, bottom = Kit.tight), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f)) { DField(q, setQ, Msg.android_search_hint, Modifier.focusRequester(focus).testTag("home.searchfield")) }
        IconButton(onClick = close, modifier = Modifier.size(Kit.touch).testTag("home.search.close")) { Icon(Icons.Default.Close, Msg.common_close, tint = Kit.dim) }
    }
}

/** The state of the work in one line: how many things wait, and what runs, which is a press away. */
@Composable
private fun HomeTitle(needs: Int, running: Int, toRunning: () -> Unit) {
    // with no hub there is nothing to count: "nothing needs you" would be a guess
    val conn = DataClient.conn; val blind = needs == 0 && conn != DataClient.Conn.ONLINE
    Row(Modifier.fillMaxWidth().padding(start = Kit.gutter, end = Kit.small, bottom = Kit.tight), verticalAlignment = Alignment.CenterVertically) {
        Text(if (needs > 0) Msg.surface_needs_count(needs) else if (blind) Msg.native_hub_state(if (conn == DataClient.Conn.OFFLINE) "offline" else "connecting") else Msg.surface_needs_none, Modifier.weight(1f).semantics { heading() }.testTag("home.title"),
            color = Kit.text, fontFamily = BpUi, fontSize = if (needs > 0) 30.sp else 24.sp, lineHeight = 36.sp, fontWeight = FontWeight.Bold, maxLines = 2, overflow = TextOverflow.Ellipsis)
        if (running > 0) Row(Modifier.clip(dShape).clickable(onClick = toRunning).heightIn(min = Kit.touch).padding(horizontal = Kit.small).testTag("home.title.running"), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(8.dp).background(Kit.accent, CircleShape)); Spacer(Modifier.width(7.dp))
            Text(Msg.ios_sections_running(running), color = Kit.accent, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
            Icon(Icons.Default.ExpandMore, null, tint = Kit.accent, modifier = Modifier.size(20.dp))
        } else if (!blind) Text(Msg.surface_threads_none, Modifier.padding(end = Kit.small), color = Kit.dim, fontFamily = BpUi, fontSize = 14.sp, maxLines = 1)
    }
}

/** Under the thumb: the uberbot, search, and New. */
@Composable
private fun HomeBar(bub: DataClient.Bot?, bubAsks: Boolean, door: HomeDoor, search: () -> Unit, modifier: Modifier) {
    val ground = Kit.ground
    Row(modifier.fillMaxWidth().background(androidx.compose.ui.graphics.Brush.verticalGradient(0f to ground.copy(alpha = 0f), .3f to ground.copy(alpha = .96f), 1f to ground)).padding(start = Kit.side, end = Kit.side, top = 20.dp, bottom = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
        if (bub != null) Box(Modifier.size(52.dp).testTag("home.bub.quick").clickable(onClickLabel = bub.name) { door.open(bub.thread) }, contentAlignment = Alignment.Center) {
            Box(Modifier.matchParentSize().clip(CircleShape).background(Kit.well))
            if (DataClient.has("cats")) BouncingBotCat(bub.look, bub.color, 34.dp, bubAsks) else Text("@", color = Kit.accent, fontFamily = BpUi, fontSize = 20.sp, fontWeight = FontWeight.Bold)
            if (bubAsks) Box(Modifier.align(Alignment.TopEnd).size(13.dp).background(ground, CircleShape).padding(2.dp).background(Kit.bad, CircleShape))
        }
        if (DataClient.has("search")) Row(Modifier.weight(1f).height(52.dp).clip(CircleShape).background(Kit.well).clickable(onClick = search).padding(horizontal = Kit.gutter).testTag("home.search.toggle"), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.Search, null, tint = Kit.dim, modifier = Modifier.size(22.dp)); Spacer(Modifier.width(10.dp))
            Text(Msg.common_search, color = Kit.dim, fontFamily = BpUi, fontSize = 16.sp, maxLines = 1)
        } else Spacer(Modifier.weight(1f))
        Box {
            var creating by remember { mutableStateOf(false) }
            Box(Modifier.size(52.dp).clip(CircleShape).background(Kit.accent).clickable { creating = true }.testTag("home.new"), contentAlignment = Alignment.Center) { Icon(Icons.Default.Add, Msg.project_create_group, tint = Kit.onAccent, modifier = Modifier.size(26.dp)) }
            DropdownMenu(creating, { creating = false }, Modifier.testTag("home.new.menu")) { HomeNewItems({ creating = false }, door.newThread, door.addProject) }
        }
    }
}

/** Needs you (the first that one press can answer, whole; a few more as rows), then what runs, then the hub's other lists, in its order. */
private fun KitFeed.inbox(sections: List<DSection>, door: HomeDoor, asks: FocusAsks, requests: Map<String, HomeAsk>, allNeeds: Boolean, showAll: () -> Unit, answer: suspend (HomeAsk, Boolean) -> Unit) {
    if (asks.count > 0 && sections.none { it.id == "needs" }) group { askRows(asks) }
    for (s in sections) {
        if (s.kind == "note") { group { row("sec:${s.id}") { NoteSectionRow(s) } }; continue }
        val extra = if (s.id == "needs") asks.count else 0
        if (extra == 0 && s.rows.isEmpty() && !(s.fold && s.count > 0)) continue
        // a question is answered in words: an older hub calls it an approval as well
        var rows = if (s.id != "needs") s.rows else s.rows.map { r -> if (requests[r.id]?.kind in listOf("question", "input") && r.label == "Approve") r.copy(label = "Input") else r }
        var hidden = 0
        if (s.id == "needs") {
            // the title says what this list is; the hub's one thing to do with all of it stands at its foot
            val whole = rows.firstOrNull { requests[it.id]?.approval == true && it.need == null && !it.off }
            if (whole != null) { item("need:${whole.id}") { HomeNeedCard(whole, requests.getValue(whole.id), door, answer) }; rows = rows - whole }
            if (!allNeeds && rows.size > NEEDS_ROWS + 1) { hidden = rows.size - NEEDS_ROWS; rows = rows.take(NEEDS_ROWS) }
        } else item("sec:${s.id}") { Box(Modifier.padding(horizontal = Kit.side).padding(top = Kit.small)) { SectionHead(s.copy(count = maxOf(s.count, s.rows.size)), null) } }
        group {
            if (extra > 0) askRows(asks)
            rows.forEach { r -> row("sn:${s.id}:${r.id}", 48.dp) { HomeRow(s, r, door) } }
            if (hidden > 0) row("needs.more") { KitMore(Msg.gpui_mgmt_checks_more(hidden), Modifier.testTag("home.needs.more"), press = showAll) }
            else if (s.more > 0 && s.toggle.isNotEmpty()) row("sec-more:${s.id}") { KitMore(Msg.gpui_mgmt_checks_more(s.more), Modifier.testTag("home.more.${s.id}")) { DataClient.toggleSection(s.toggle) } }
            if (s.id == "needs") s.headAction?.let { a -> row("needs.act") { KitMore(Tr.t(a.label), Modifier.testTag("home.section.headact.needs")) { DataClient.rowAct(a.action, a.value) } } }
        }
        if (s.id == "needs") item("gap:needs") { Spacer(Modifier.height(Kit.tight)) }
    }
}
@Composable
private fun HomeRow(s: DSection, r: DSecRow, door: HomeDoor) {
    if (s.kind == "agenda") { AgendaRow(r, open = door.open, openSwarm = door.openSwarm); return }
    if (s.kind == "waiting" && (r.kind == "project" || r.key.isNotEmpty())) { WaitingProjectRow(r, onClick = { door.page(r) }, onLong = { door.pageMenu(r) }); return }
    val faded = s.id == "recent" && !r.unread
    val room = r.swarmRoom
    val project: (() -> Unit)? = if (r.projectKey.isNotEmpty()) ({ door.page(r.copy(key = r.projectKey, title = r.project)) }) else null
    when {
        room != null -> SectionThread(r, showProject = true, faded = faded, sectionId = s.id, openThread = door.open, onOpenProject = project) { door.openSwarm(room) }
        r.kind == "wait" -> SectionThread(r, showProject = true, faded = faded, sectionId = s.id) { if (r.page.isNotEmpty()) door.page(r.copy(key = r.page)) }
        else -> SectionThread(r, showProject = true, faded = faded, sectionId = s.id, onOpenProject = project, open = door.open)
    }
}

/** A request whole: whose, what it asks, and its answers. Allow only where one press may allow it; a risky one is opened and read first. */
@Composable
private fun HomeNeedCard(r: DSecRow, ask: HomeAsk, door: HomeDoor, answer: suspend (HomeAsk, Boolean) -> Unit) {
    val scope = rememberCoroutineScope()
    var sending by remember(ask.id) { mutableStateOf<Boolean?>(null) }
    var problem by remember(ask.id) { mutableStateOf("") }
    // an answered request makes room for the next one under the same finger: its answers wait a moment, so a second tap does not allow something unread
    var ready by remember(ask.id) { mutableStateOf(false) }
    // taps that go on start the wait again: it is over when the finger has stopped, not after a fixed time under it
    var early by remember(ask.id) { mutableIntStateOf(0) }
    LaunchedEffect(ask.id, early) { delay(NEXT_ASK_MS); ready = true }
    val hidden = DataClient.streamer
    fun send(allow: Boolean) {
        if (sending != null || !ready) return
        sending = allow; problem = ""
        scope.launch { try { answer(ask, allow) } catch (c: kotlinx.coroutines.CancellationException) { throw c } catch (e: Exception) { problem = e.message ?: Msg.android_hub_refused } finally { sending = null } }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = Kit.side).padding(bottom = Kit.small).clip(Kit.cardShape).background(Kit.card).testTag("home.need.${r.id}")) {
        // the same press, long press and menu as a row
        SectionThread(r, showProject = true, sectionId = "needs", plain = true, open = door.open)
        Column(Modifier.fillMaxWidth().padding(start = Kit.gutter, end = Kit.gutter, bottom = Kit.medium), verticalArrangement = Arrangement.spacedBy(Kit.small)) {
            if (hidden) Text(Msg.surface_ask_hidden, color = Kit.dim, fontFamily = BpUi, fontSize = 14.sp)
            else if (ask.words.isNotEmpty()) Text(streamed(ask.words), Modifier.fillMaxWidth().clip(Kit.inner).background(Kit.ground).clickable { door.open(r.nav) }.padding(horizontal = 12.dp, vertical = 9.dp),
                // what one press allows is never shortened
                color = Kit.text, fontFamily = BpMono, fontSize = 13.sp, lineHeight = 18.sp, maxLines = if (ask.oneTap) Int.MAX_VALUE else 4, overflow = TextOverflow.Ellipsis)
            if (ask.risk == "high" && !hidden) Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Default.GppMaybe, null, tint = Kit.warn, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp))
                Text(Msg.surface_risk_high, color = Kit.warn, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.Medium)
            }
            val way = sending
            if (way != null) Row(Modifier.heightIn(min = Kit.touch), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = Kit.accent); Spacer(Modifier.width(10.dp))
                Text(if (way) Msg.surface_allowing else Msg.surface_denying, color = Kit.dim, fontFamily = BpUi, fontSize = 14.sp)
            } else Row(Modifier.pointerInput(ask.id) { awaitEachGesture { awaitFirstDown(requireUnconsumed = false, pass = androidx.compose.ui.input.pointer.PointerEventPass.Initial); if (!ready) early++ } },
                horizontalArrangement = Arrangement.spacedBy(Kit.small)) {
                val online = DataClient.conn == DataClient.Conn.ONLINE && ready
                // words that are hidden cannot be agreed to
                val one = ask.oneTap && !hidden
                if (one) KitButton(Msg.approval_allow, KitKey.Fill, Modifier.weight(1f).testTag("home.need.allow"), online) { send(true) }
                else KitButton(Msg.ios_tab_review, KitKey.Fill, Modifier.weight(1f).testTag("home.need.review")) { door.open(r.nav) }
                KitButton(Msg.approval_deny, KitKey.Plain, Modifier.weight(1f).testTag("home.need.deny"), online) { send(false) }
                if (one) KitButton(Msg.ios_tab_review, KitKey.Plain, Modifier.weight(1f).testTag("home.need.review")) { door.open(r.nav) }
            }
            if (problem.isNotEmpty()) Text(streamed(Tr.t(problem)), Modifier.testTag("home.need.problem"), color = Kit.bad, fontFamily = BpUi, fontSize = 13.sp)
        }
    }
}

/** Projects: the hub's lists (pinned, recent, groups, quiet), a card each, then the old chats. */
private fun KitFeed.bench(bench: List<DSection>, door: HomeDoor) {
    if (!benchShows(bench)) {
        val none = DataClient.projects.isEmpty()
        item("bench.empty") {
            if (!none) LaunchedEffect(DataClient.projects.size) { DataClient.loadSections() }
            Column(Modifier.fillMaxWidth().padding(Kit.large), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(streamed(if (DataClient.listsLoaded && none) Msg.android_projects_none else Msg.viewer_loading), color = Kit.dim, fontFamily = BpUi, fontSize = 16.sp)
                if (DataClient.listsLoaded && none) { Spacer(Modifier.height(Kit.medium)); KitButton(Msg.project_create, KitKey.Fill, Modifier.testTag("home.add"), onClick = door.addProject) }
            }
        }
    } else benchRows(bench, door.open, door.page, door.pageMenu, door.rename, door.openSwarm, door.roomMenu, door.room)
    val hist = DataClient.history
    if (hist.count > 0) {
        item("history") {
            Box(Modifier.padding(horizontal = Kit.side).padding(top = Kit.small).clip(dShape).clickable { DataClient.showHistory(!DataClient.historyOpen) }.testTag("home.history")) { KitHead(hist.title, open = DataClient.historyOpen) }
        }
        group {
            hist.shown(DataClient.historyOpen).forEach { t -> row("h:${t.id}", 40.dp) { ThreadRow(t, { door.open(t.id) }) } }
            if (DataClient.historyOpen && hist.next != null) row("history.more") {
                val more = rememberCoroutineScope()
                KitMore(Msg.common_more, Modifier.testTag("home.history.more")) { more.launch { DataClient.loadHistory(more = true) } }
            }
        }
    }
}

/** The uberbot, the other bots and the rooms, each bot with the threads it owns under it. */
private fun KitFeed.crew(bub: DataClient.Bot?, bots: List<DataClient.Bot>, rooms: List<DataClient.Room>, botNeeds: (DataClient.Bot) -> Boolean, workAll: Set<String>, setWorkAll: (Set<String>) -> Unit, door: HomeDoor) {
    if (bub != null) group { row("crew.bub") { BotRow(bub, botNeeds(bub), door) }; botWork(bub, workAll, setWorkAll, door.open) }
    item("crew.bots.head") { Box(Modifier.padding(horizontal = Kit.side).padding(top = Kit.small)) { KitHead(Msg.sidebar_crew_bots, count = bots.size, action = Msg.bots_new, actionTag = "home.crew.new") { door.newThread(DataClient.CHATS) } } }
    if (bots.isNotEmpty()) group { for (b in bots) { row("cb:${b.id}", 60.dp) { BotRow(b, botNeeds(b), door) }; botWork(b, workAll, setWorkAll, door.open) } }
    if (rooms.isNotEmpty()) {
        item("crew.rooms.head") { Box(Modifier.padding(horizontal = Kit.side).padding(top = Kit.small)) { KitHead(Msg.sidebar_crew_rooms, count = rooms.size) } }
        group { rooms.forEach { r -> row("cr:${r.id}", 48.dp) { Box(Modifier.testTag("side.#${r.name}")) { SectionRoom(r, 16, if (r.delete) ({ door.roomMenu(r) }) else null) { door.room(r) } } } } }
    }
    if (bub == null && bots.isEmpty() && rooms.isEmpty()) group { row("crew.empty") {
        Text(if (DataClient.listsLoaded) Msg.mobile_crew_empty else Msg.viewer_loading, Modifier.padding(Kit.gutter).testTag("crew.empty"), color = Kit.dim, fontFamily = BpUi, fontSize = 15.sp)
    } }
}
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun BotRow(b: DataClient.Bot, needs: Boolean, door: HomeDoor) {
    Row(Modifier.fillMaxWidth().combinedClickable(onClick = { door.open(b.thread) }, onLongClick = if (b.delete) ({ door.botMenu(b) }) else null).heightIn(min = 60.dp).padding(start = Kit.gutter, end = if (b.work.key.isEmpty()) Kit.gutter else Kit.tight, top = 6.dp, bottom = 6.dp)
        .testTag(if (b.uber) "crew.bub" else "side.@${b.name}"), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.width(40.dp), contentAlignment = Alignment.Center) {
            if (DataClient.has("cats")) BouncingBotCat(b.look, b.color, if (b.uber) 40.dp else 32.dp, needs) else Text("@", color = Kit.accent, fontFamily = BpUi, fontSize = 18.sp, fontWeight = FontWeight.Bold)
        }
        Column(Modifier.weight(1f).padding(start = Kit.medium)) {
            Text(streamed(b.name), color = Kit.text, fontFamily = BpUi, fontSize = 16.sp, fontWeight = if (needs || b.uber) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1, overflow = TextOverflow.Ellipsis)
            BotSays(b)
        }
        BotFold(b.work)
    }
}

/** How a bot is, in words, at the end of its row. */
@Composable
private fun BotSays(b: DataClient.Bot, modifier: Modifier = Modifier) {
    // folded away, its threads still say that one asks, failed or works
    val w = b.work; val asks = w.folded && w.needs > 0; val failed = w.folded && w.failed > 0; val works = w.folded && w.running > 0
    Text(streamed(if (asks) Msg.sidebar_needs else if (failed) Msg.notify_failed else if (works) Msg.gpui_sections_running(w.running) else onMachine(Tr.t(b.note).ifEmpty { Msg.bots_mood_sleep }, b.mark)),
        color = if (asks || failed) dcs.error else if (works) dcs.primary else dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
        modifier = modifier)
}
/** The chevron that folds a bot's threads away or back; the hub keeps it, as a project's. Nothing for a bot that has none. */
@Composable
private fun BotFold(w: DataClient.Work) {
    if (w.key.isEmpty()) return
    Box(Modifier.size(48.dp).clickable { DataClient.rowAct("project-fold", w.key) }.testTag("home.bot.fold.${w.key}"), contentAlignment = Alignment.Center) {
        Icon(if (w.folded) Icons.Default.ChevronRight else Icons.Default.ExpandMore, if (w.folded) Msg.common_show else Msg.common_hide, tint = Kit.dim, modifier = Modifier.size(20.dp))
    }
}
/** The threads a bot owns, under its row: a project's thread rows, one step in. `all`: the bots whose "n more" was pressed. */
private fun KitRows.botWork(b: DataClient.Bot, all: Set<String>, setAll: (Set<String>) -> Unit, open: (String) -> Unit) {
    val on = b.id in all
    b.work.shown(on).forEach { r -> row("bw:${b.id}:${r.id}", 76.dp) { SectionThread(r, indent = 48, owned = true, open = open) } }
    if (b.work.more > 0) row("bw.more:${b.id}") {
        KitMore(if (on) Msg.todos_fewer else Msg.web_bots_more(b.work.more), Modifier.testTag("home.bot.more.${b.id}"), start = 76.dp) { setAll(if (on) all - b.id else all + b.id) }
    }
}
