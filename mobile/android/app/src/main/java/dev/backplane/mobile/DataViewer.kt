package dev.backplane.mobile

import androidx.compose.ui.draw.clip
import kotlinx.coroutines.flow.first
import android.graphics.BitmapFactory
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.json.JSONArray
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlin.math.abs

// The viewer over a thread (the desktop's right rail): Board, Schematic, 3D, Mech, Files and Browser, on the data/1 viewer requests (native/host/src/data/ext.rs).
// Plots and models arrive as the hub's own binary frames and are drawn by the app's GPU view (PlotStore, PlotSurface: pinch, pan, orbit, tap to inspect).
private val tabs = listOf("Board", "Schematic", "3D", "Gerbers", "Split", "Mech", "System", "Files", "Diff", "Review", "Browser")
/** A tab's name on screen (the list above holds its id: tags, links and the debug intent use it). */
private fun tabLabel(t: String) = when (t) { "Board" -> Msg.viewer_board; "Schematic" -> Msg.viewer_schematic; "3D" -> Msg.viewer_solid; "Gerbers" -> Msg.gpui_gerbers; "Split" -> Msg.android_viewer_split; "Mech" -> Msg.viewer_mech; "System" -> Msg.gpui_c_system_title; "Files" -> Msg.viewer_files; "Diff" -> Msg.viewer_diff; "Review" -> Msg.viewer_review; "Browser" -> Msg.bots_tab_browser; else -> t }

/** A file asked to be opened from the Files tab: the viewer jumps to its tab with the path. */
private data class Target(val tab: String, val path: String)

@Composable
fun ViewerScreen(thread: DThread, file: String = "", line: Int = 0, back: () -> Unit) {
    // a linked file opens where it belongs: a board or schematic in its tab, a model in Mech, anything else previewed in Files
    val fx = ext(file)
    var tab by remember { mutableStateOf(when { file.isEmpty() -> "Files"; fx == "kicad_pcb" || fx == "pcbdoc" -> "Board"; fx == "kicad_sch" || fx == "schdoc" -> "Schematic"; fx in cadExt -> "Mech"; else -> "Files" }) }
    ShareOrigin { tab }
    var lastDesignTab by remember(thread.id) { mutableStateOf(if (ViewerRail.isSplitDesignTab(tab)) tab else "Board") }
    var target by remember { mutableStateOf<Target?>(when { fx == "kicad_pcb" || fx == "pcbdoc" -> Target("Board", file); fx == "kicad_sch" || fx == "schdoc" -> Target("Schematic", file); fx in cadExt -> Target("Mech", file); else -> null }) }
    var files by remember(thread.id) { mutableStateOf<DataClient.ProjectFiles?>(null) }
    var railState by remember(thread.id) { mutableStateOf(ViewerRailState(threadId = thread.id)) }
    var railRefreshTick by remember(thread.id) { mutableIntStateOf(0) }
    var filesListingSig by remember(thread.id) { mutableStateOf("") }
    val viewerScope = rememberCoroutineScope()
    val hasRail = DataClient.has("rail")
    val hasProjectRail = DataClient.has("rail.project")
    val hasGerbers = DataClient.has("gerbers")
    val strip = remember(railState, hasRail, hasGerbers) {
        railState.strip(hasRail = hasRail, gerbersSupported = hasGerbers)
    }
    val splitToggle = remember(railState, hasRail, tab) {
        railState.splitToggle(hasRail = hasRail, currentTab = tab)
    }
    val gerbersToggle = remember(railState, hasRail, hasGerbers, tab) {
        railState.gerbersToggle(hasRail = hasRail, gerbersSupported = hasGerbers, currentTab = tab)
    }
    LaunchedEffect(tab) {
        if (ViewerRail.isSplitDesignTab(tab)) lastDesignTab = tab
    }
    val online = DataClient.conn == DataClient.Conn.ONLINE
    val liveThread = DataClient.threads.firstOrNull { it.id == thread.id }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val boardStore = remember(ctx) { SharedPrefsBoardStore(ctx.getSharedPreferences("data.ui", android.content.Context.MODE_PRIVATE)) }
    val scope = BoardPreference(DataClient.usingKey, thread.project, thread.id)
    val currentScope by rememberUpdatedState(scope)
    var loadedScope by remember(thread.id) { mutableStateOf<BoardPreference?>(null) }
    var linkedBoard by remember(thread.id, file) { mutableStateOf("") }
    // the project's boards (two or more: the hub's `boards`): a pick shows that board on Board, Schematic, 3D and Split, as the desktop's Boards menu does
    var boardPick by remember(thread.id) { mutableStateOf("") }
    var sheetPick by remember(thread.id, boardPick) { mutableStateOf("") }
    var sheetInstance by remember(thread.id, boardPick) { mutableStateOf("") }
    var sheetNameHint by remember(thread.id, boardPick) { mutableStateOf("") }
    var standaloneRoot by remember(thread.id, boardPick) { mutableStateOf("") }
    val designStep = DataClient.entries[thread.id]?.lastOrNull { it.kind == "step" }?.id.orEmpty()
    fun selectBoard(path: String, reply: DataClient.ProjectFiles) {
        val rel = BoardPreference.relativePath(path, reply.root)
        if (rel.isEmpty()) return
        val selected = reply.boards.firstOrNull {
            val sch = if (it.default) reply.sch else it.sch
            it.value == rel || BoardPreference.relativePath(sch, reply.root) == rel
        }
        if (selected != null) {
            linkedBoard = selected.value
            boardPick = selected.value
        }
    }
    fun accept(reply: DataClient.ProjectFiles, forScope: BoardPreference) {
        if (forScope != currentScope) return
        val available = reply.boards.map { it.value }
        val saved = forScope.saved(available, boardStore)
        val rel = BoardPreference.relativePath(target?.path.orEmpty(), reply.root)
        val selected = if (rel.isEmpty()) null else reply.boards.firstOrNull {
            val sch = if (it.default) reply.sch else it.sch
            it.value == rel || BoardPreference.relativePath(sch, reply.root) == rel
        }
        if (selected != null) linkedBoard = selected.value
        val next = BoardPreference.resolve(
            choices = available,
            explicit = linkedBoard,
            saved = saved,
            active = reply.activeBoard,
            projectDefault = reply.boards.firstOrNull { it.default }?.value.orEmpty(),
        ).orEmpty()
        files = reply
        loadedScope = forScope
        boardPick = next
    }
    val sourceSignal = listOf(
        liveThread?.state.orEmpty(),
        liveThread?.updatedAt?.toString().orEmpty(),
        files?.root.orEmpty(),
        files?.pcb.orEmpty(),
        files?.sch.orEmpty(),
        files?.boards?.size?.toString().orEmpty(),
        DataClient.plots.frame?.key.orEmpty(),
        DataClient.plots.frame?.none.orEmpty(),
        DataClient.plots.mesh?.none.orEmpty(),
        filesListingSig,
    ).joinToString("|")
    LaunchedEffect(hasRail) {
        railState = railState.onFeatureChanged(hasRail)
    }
    LaunchedEffect(scope, online, liveThread?.state, designStep, filesListingSig) {
        if (loadedScope != null && loadedScope != scope) {
            files = null; loadedScope = null; linkedBoard = ""; boardPick = ""; target = null; sheetPick = ""; sheetInstance = ""; sheetNameHint = ""; standaloneRoot = ""
        }
        if (!online) return@LaunchedEffect
        if (files == null) {
            // a slow or dropped answer is asked again (three tries): without it the picker and the pages' files never came until the viewer was reopened
            for (i in 0 until 3) {
                val reply = runCatching { DataClient.viewerFiles(thread.id) }.getOrNull()
                if (reply != null) { accept(reply, scope); break }
                kotlinx.coroutines.delay(1500L * (i + 1))
            }
        } else {
            runCatching { DataClient.viewerFiles(thread.id) }.getOrNull()?.let { accept(it, scope) }
        }
        if (!hasRail && files?.pcb?.isNotEmpty() == true && tab == "Files" && file.isEmpty() && railState.localSelectionSeq == 0) tab = "Board"
        DataClient.openViewerTab?.takeIf { it in tabs }?.let { tab = it; railState = railState.onLocalSelect(); DataClient.openViewerTab = null }
    }
    LaunchedEffect(thread.id, online, hasRail, hasProjectRail, hasGerbers, sourceSignal, railRefreshTick) {
        if (!hasRail) {
            railState = railState.onFeatureChanged(false)
            return@LaunchedEffect
        }
        if (!online) return@LaunchedEffect
        val (nextState, req) = railState.beginRequest(thread.id, hasRail = true)
        railState = nextState
        val res = when (val railTarget = ViewerRail.railTarget(thread.id, hasProjectRail = hasProjectRail)) {
            is ViewerRailTarget.Project -> runCatching {
                DataClient.viewerRailProject(railTarget.projectId, page = ViewerRail.idForTab(tab), diff = tab == "Diff")
            }.recoverCatching {
                DataClient.viewerRail(thread.id, page = ViewerRail.idForTab(tab), diff = tab == "Diff")
            }
            is ViewerRailTarget.Thread -> runCatching {
                DataClient.viewerRail(railTarget.threadId, page = ViewerRail.idForTab(tab), diff = tab == "Diff")
            }
        }
        res.onSuccess { got ->
            val out = railState.onReply(
                token = req,
                entries = got.entries,
                has = got.has,
                hasRail = DataClient.has("rail"),
                gerbersSupported = DataClient.has("gerbers"),
                currentTab = tab,
                hasFileLink = file.isNotEmpty(),
                openedTab = target?.tab.orEmpty(),
            )
            if (out.refetch) {
                railRefreshTick++
            } else if (out.accepted) {
                railState = out.state
                if (out.stopWatch) {
                    DataClient.stopWatchAwait(thread.id)
                }
                if (out.tab != tab) target = null
                tab = out.tab
            }
        }.onFailure {
            railState = railState.onFailure(req, hasRail = DataClient.has("rail"))
        }
    }
    val board = files?.board(boardPick)
    // the panels under the drawing (BOM, Checks, Lifecycle, Fab, Plan) are of the board or file link on show
    val root = files?.root.orEmpty()
    val targetPath = target?.path?.takeIf { target?.tab == tab }
    val panelsOf = PlanFloorplannerModel.resolveMgmtProject(
        targetPath,
        board?.let { PlanBoardRef(it.value, it.pcb, it.sch, it.project) },
        files?.boards.orEmpty().map { PlanBoardRef(it.value, it.pcb, it.sch, it.project) },
        root,
    )
    DisposableEffect(thread.id) { DataClient.viewerThread = thread.id; onDispose { DataClient.stopWatch(thread.id); DataClient.lightRefs = emptyList() } }
    Column(Modifier.fillMaxSize()) {
        DBar(Msg.android_viewer_title(thread.title.ifEmpty { Msg.thread_new }), back)
        // the strip scrolls on a phone: a fade at an edge it scrolls past, and the tab on show is brought into view (when the viewer opens, on a change)
        val tabScroll = rememberScrollState()
        val tabAt = remember(thread.id) { mutableStateMapOf<String, Pair<Int, Int>>() }   // a tab's x and width in the strip
        var stripW by remember { mutableIntStateOf(0) }
        val selAt = tabAt[tab]
        LaunchedEffect(tab, selAt, stripW) { if (selAt != null && stripW > 0) tabScroll.animateScrollTo((selAt.first + selAt.second / 2 - stripW / 2).coerceIn(0, tabScroll.maxValue)) }
        Row(
            Modifier
                .fillMaxWidth()
                .background(dcs.background)
                .padding(vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
        Box(Modifier.weight(1f).onSizeChanged { stripW = it.width }) {
        Row(
            Modifier
                .fillMaxWidth()
                .horizontalScroll(tabScroll)
                .padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            strip.forEachIndexed { idx, item ->
                if (idx > 0 && item.group.isNotEmpty() && strip[idx - 1].group.isNotEmpty() && item.group != strip[idx - 1].group) {
                    Box(Modifier.padding(horizontal = 2.dp).width(1.dp).height(18.dp).background(dcs.outlineVariant.copy(alpha = 0.6f)))
                }
                val t = item.tab
                val active = ViewerRail.isTabLit(item, tab, railState.entries)
                val fg = if (active) dcs.onPrimary else if (item.disabled) dfaint else dcs.onSurface
                val bg = if (active) dcs.primary else if (item.disabled) Color.Transparent else dcs.surfaceContainerLow
                val label = if (item.label.isNotEmpty()) Tr.t(item.label) else tabLabel(t)
                val pillShape = RoundedCornerShape(10.dp)
                Box(
                    Modifier
                        .onGloballyPositioned { c -> val at = c.positionInParent().x.toInt() to c.size.width; if (tabAt[t] != at) tabAt[t] = at }
                        .heightIn(min = 40.dp)
                        .clip(pillShape)
                        .background(bg)
                        .semantics {
                            selected = active
                            if (item.disabled) {
                                stateDescription = if (item.why.isEmpty()) Msg.gpui_disabled else "${Msg.gpui_disabled}: ${Tr.t(item.why)}"
                            } else if (item.badge != null && !item.badge.isDot) {
                                stateDescription = item.badge.text
                            }
                        }
                        .clickable {
                            val out = railState.tap(item, tab)
                            railState = out.state
                            if (out.tabChanged) {
                                if (out.stopWatch) {
                                    viewerScope.launch {
                                        DataClient.stopWatchAwait(thread.id)
                                        target = null
                                        tab = out.tab
                                    }
                                } else {
                                    target = null
                                    tab = out.tab
                                }
                            }
                        }
                        .padding(horizontal = 13.dp, vertical = 8.dp)
                        .testTag("vtab.$t"),
                    contentAlignment = Alignment.Center,
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                        Text(
                            streamed(label),
                            color = fg,
                            fontFamily = BpUi,
                            fontSize = 13.sp,
                            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                            maxLines = 1,
                        )
                        item.badge?.let { ViewerRailBadgeChip(it, active) }
                    }
                }
            }
        }
        // drawn over the strip's ends, no pointer input of their own: a touch goes through to the tab under them
        if (tabScroll.canScrollBackward) Box(Modifier.matchParentSize().wrapContentWidth(Alignment.Start).width(24.dp).background(Brush.horizontalGradient(listOf(dcs.background, Color.Transparent))))
        if (tabScroll.canScrollForward) Box(Modifier.matchParentSize().wrapContentWidth(Alignment.End).width(24.dp).background(Brush.horizontalGradient(listOf(Color.Transparent, dcs.background))))
        }
        if (gerbersToggle.visible) {
            Spacer(Modifier.width(4.dp))
            val gFg = if (gerbersToggle.active) dcs.onPrimary else dcs.onSurface
            val gBg = if (gerbersToggle.active) dcs.primary else dcs.surfaceContainerLow
            Box(
                Modifier
                    .padding(end = if (splitToggle.visible) 4.dp else 10.dp)
                    .heightIn(min = 40.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(gBg)
                    .semantics { selected = gerbersToggle.active }
                    .clickable {
                        val out = railState.toggleGerbers(tab)
                        railState = out.state
                        if (out.tabChanged) {
                            target = null
                            tab = out.tab
                        }
                    }
                    .padding(horizontal = 10.dp, vertical = 8.dp)
                    .testTag("vtab.Gerbers"),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    streamed(Msg.gpui_gerbers),
                    color = gFg,
                    fontFamily = BpUi,
                    fontSize = 12.sp,
                    fontWeight = if (gerbersToggle.active) FontWeight.SemiBold else FontWeight.Medium,
                    maxLines = 1,
                )
            }
        }
        if (splitToggle.visible) {
            val splitFg = if (splitToggle.active) dcs.onPrimary else dcs.onSurface
            val splitBg = if (splitToggle.active) dcs.primary else dcs.surfaceContainerLow
            Box(
                Modifier
                    .padding(end = 10.dp)
                    .size(40.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(splitBg)
                    .semantics {
                        selected = splitToggle.active
                        contentDescription = Msg.android_viewer_split
                    }
                    .clickable {
                        val out = railState.toggleSplit(tab, lastDesignTab)
                        railState = out.state
                        if (out.tabChanged) {
                            target = null
                            tab = out.tab
                        }
                    }
                    .testTag("vtab.Split"),
                contentAlignment = Alignment.Center,
            ) {
                Row(
                    Modifier.size(16.dp).border(1.5.dp, splitFg, RoundedCornerShape(3.dp)),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Spacer(Modifier.weight(1f))
                    Box(Modifier.fillMaxHeight().width(1.5.dp).background(splitFg))
                    Spacer(Modifier.weight(1f))
                }
            }
        }
        }
        if (railState.disabledWhy.isNotEmpty()) {
            DMono(Tr.t(railState.disabledWhy), dfaint, 11, Modifier.fillMaxWidth().background(dcs.surface).padding(horizontal = 12.dp, vertical = 6.dp).testTag("vtab.why"), lines = 1)
        }
        DLine()
        renderBoard(tab, targetPath, board?.pcb, files?.pcb)?.let { pcb ->
            androidx.compose.runtime.key(DataClient.usingKey, thread.id, pcb) { RenderHeader(thread.id, pcb, supported = files?.sexcrandr == true) }
        }
        val edaBackends = files?.edaBackends.orEmpty()
        if (edaBackends.size > 1 && tab in setOf("Board", "Schematic", "3D", "Split")) {
            Row(
                Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                DMono(Msg.eda_backend, dcs.onSurfaceVariant, 11)
                Spacer(Modifier.weight(1f))
                edaBackends.forEach { b ->
                    val on = files?.cad == b
                    DBtn(
                        if (b == "kicad") Tr.t("KiCad") else b,
                        on,
                        small = true,
                        modifier = Modifier.testTag("viewer.eda.$b"),
                    ) {
                        if (!on) {
                            viewerScope.launch {
                                runCatching { DataClient.setViewerEda(thread.id, b) }.onSuccess { updated ->
                                    if (scope != currentScope) return@onSuccess
                                    linkedBoard = ""
                                    sheetPick = ""
                                    sheetInstance = ""
                                    sheetNameHint = ""
                                    standaloneRoot = ""
                                    target = null
                                    DataClient.lightRefs = emptyList()
                                    accept(updated, scope)
                                    railRefreshTick++
                                }
                            }
                        }
                    }
                }
            }
            DLine()
        }
        if (board != null && tab in setOf("Board", "Schematic", "3D", "Split")) BoardPicker(files?.boards.orEmpty(), board) { picked ->
            val currentFiles = files
            if (scope == loadedScope && scope == currentScope && currentFiles != null && currentFiles.boards.any { it.value == picked.value }) {
                scope.pick(picked.value, currentFiles.boards.map { it.value }, boardStore)
                linkedBoard = ""
                boardPick = picked.value
                sheetPick = ""
                sheetInstance = ""
                sheetNameHint = ""
                standaloneRoot = ""
                target = null
                DataClient.lightRefs = emptyList()
            }
        }
        val topSch = board?.sch.orEmpty().ifEmpty { files?.sch.orEmpty() }
        val rawTargetSch = target?.path?.takeIf { target?.tab == "Schematic" }.orEmpty()
        val activeSheets = remember(DataClient.sheetHierarchy, files?.root, topSch, rawTargetSch, standaloneRoot) {
            val f = files ?: return@remember emptyList()
            resolveActiveSheets(DataClient.sheetHierarchy, f.root, topSch, rawTargetSch, standaloneRoot)
        }
        // Hand this down as a lambda, never as `::openSheet`: two references to one local function are equal whatever they captured, so Compose keeps the
        // first one, made before the hub's sheets came, and a tap then looks its row up in an empty list (issue #3948; LocalFunctionReferenceTest).
        fun openSheet(idOrPath: String, nameHint: String = "") {
            if (idOrPath.isEmpty()) {
                if (standaloneRoot.isNotEmpty()) {
                    sheetPick = standaloneRoot
                    sheetInstance = activeSheets.firstOrNull { !it.cycle && sheetFileMatches(it.file, standaloneRoot, root) }?.id.orEmpty()
                } else {
                    sheetPick = ""
                    sheetInstance = ""
                }
                sheetNameHint = ""
                target = null
                DataClient.lightRefs = emptyList()
                return
            }
            val matched = activeSheets.firstOrNull { it.id == idOrPath }
                ?: activeSheets.firstOrNull { !it.cycle && sheetFileMatches(it.file, idOrPath, root) && (nameHint.isEmpty() || it.name == nameHint) }
                ?: activeSheets.firstOrNull { !it.cycle && sheetFileMatches(it.file, idOrPath, root) }
            val nextStandalone = resolveNextStandaloneRoot(
                currentStandaloneRoot = standaloneRoot,
                rawTargetSch = rawTargetSch,
                topSch = topSch,
                activeSheets = activeSheets,
                root = root,
            )
            standaloneRoot = nextStandalone
            if (matched != null) {
                val isBoardRoot = matched.ordinal == 0 && matched.file == activeSheets.first().file && nextStandalone.isEmpty()
                val safeFile = resolveProjectSheetPath(matched.file, "", root) ?: matched.file
                sheetPick = if (isBoardRoot) "" else safeFile
                sheetInstance = matched.id
                sheetNameHint = matched.name
            } else {
                val file = sheetFileOf(idOrPath)
                sheetPick = resolveProjectSheetPath(file, "", root) ?: normalizeWatchPath(file, root)
                sheetInstance = ""
                sheetNameHint = nameHint
            }
            target = null
            DataClient.lightRefs = emptyList()
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            when (tab) {
                // the management panels (BOM, Checks, Lifecycle, Fab) beside the drawing: tabs under it, a panel over its lower part (DataMgmt.kt)
                "Board" -> {
                    var hasPanels by remember(root) { mutableStateOf(false) }
                    var mgmtOpen by remember(root) { mutableStateOf("") }
                    var mgmtH by remember { mutableIntStateOf(0) }
                    val density = androidx.compose.ui.platform.LocalDensity.current
                    var gap by remember { mutableIntStateOf(with(density) { 50.dp.roundToPx() }) } // the closed strip's own height
                    Box(Modifier.fillMaxSize()) {
                        Column(Modifier.fillMaxSize()) {
                            Box(Modifier.weight(1f)) {
                                // what an open panel covers of the drawing's lower part: a BOM row's parts are centred in the rest
                                PlotTab(thread, "board", target?.path?.takeIf { target?.tab == "Board" } ?: board?.pcb.orEmpty(), files == null || files?.pcb.orEmpty().isNotEmpty() || board != null || target != null, Msg.android_viewer_noboard,
                                    cover = if (hasPanels && mgmtOpen.isNotEmpty() && mgmtOpen != "plan") (mgmtH - gap).coerceAtLeast(0) else 0)
                            }
                            if (hasPanels && mgmtOpen != "plan") Spacer(Modifier.height(with(density) { gap.toDp() }))
                        }
                        MgmtHost(panelsOf, root, Modifier.align(Alignment.BottomCenter).onSizeChanged { mgmtH = it.height; if (mgmtOpen.isEmpty() && it.height > 0) gap = it.height }) { has, op ->
                            hasPanels = has
                            mgmtOpen = op
                        }
                    }
                }
                "Schematic" -> Column(Modifier.fillMaxSize()) {
                    // the sheet on show: the one picked, else the board's top sheet; its sheets come with it (the hub's `sheets`, read from `tree`)
                    val schPath = rawTargetSch.ifEmpty { sheetPick.ifEmpty { board?.sch.orEmpty() } }
                    val watchTree = when {
                        rawTargetSch.isNotEmpty() -> ""
                        standaloneRoot.isNotEmpty() -> standaloneRoot
                        else -> board?.sch.orEmpty()
                    }
                    val currentSchFile = normalizeWatchPath(schPath, root).ifEmpty { activeSheets.firstOrNull()?.file ?: topSch }
                    val showFallbackBar = activeSheets.size <= 1 && sheetPick.isNotEmpty() &&
                        (standaloneRoot.isEmpty() || !sheetFileMatches(sheetPick, standaloneRoot, root))
                    if (activeSheets.size > 1) SheetPicker(activeSheets, currentSchFile, sheetInstance, root, sheetNameHint) { picked ->
                        openSheet(picked.id, picked.name)
                    } else if (showFallbackBar) {
                        PickerHead(
                            what = Msg.android_viewer_sheet,
                            name = sheetNameHint.ifEmpty { sheetPick.substringAfterLast('/') },
                            sub = "",
                            tag = "viewer.sheets",
                            leadingAction = {
                                Box(
                                    Modifier.size(36.dp).clip(dShape).clickable { openSheet("") }.testTag("viewer.sheets.up"),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(Icons.Default.ArrowUpward, standaloneRoot.ifEmpty { topSch }.substringAfterLast('/').ifEmpty { Msg.android_viewer_sheet }, tint = dcs.primary, modifier = Modifier.size(18.dp))
                                }
                            },
                        ) { openSheet("") }
                    }
                    var hasPanels by remember(root) { mutableStateOf(false) }
                    var mgmtOpen by remember(root) { mutableStateOf("") }
                    val density = androidx.compose.ui.platform.LocalDensity.current
                    var gap by remember { mutableIntStateOf(with(density) { 50.dp.roundToPx() }) } // the closed strip's own height
                    Box(Modifier.weight(1f).fillMaxWidth()) {
                        Column(Modifier.fillMaxSize()) {
                            Box(Modifier.weight(1f)) {
                                PlotTab(
                                    thread = thread,
                                    kind = "schematic",
                                    path = schPath,
                                    has = files == null || files?.sch.orEmpty().isNotEmpty() || board != null || target != null || sheetPick.isNotEmpty(),
                                    none = Msg.android_viewer_nosch,
                                    tree = watchTree,
                                    sheets = activeSheets,
                                    currentFile = currentSchFile,
                                    sheetInstance = sheetInstance,
                                    sheetNameHint = sheetNameHint,
                                    root = root,
                                    onSheet = { id, hint -> openSheet(id, hint) },
                                )
                            }
                            if (hasPanels && mgmtOpen != "plan") Spacer(Modifier.height(with(density) { gap.toDp() }))
                        }
                        MgmtHost(panelsOf, root, Modifier.align(Alignment.BottomCenter).onSizeChanged { if (mgmtOpen.isEmpty() && it.height > 0) gap = it.height }) { has, op ->
                            hasPanels = has
                            mgmtOpen = op
                        }
                    }
                }
                "3D" -> PlotTab(thread, "3d", board?.pcb.orEmpty(), files == null || files?.pcb.orEmpty().isNotEmpty() || board != null, Msg.android_viewer_noboard)
                "Gerbers" -> PlotTab(thread, "gerbers", "", true, Msg.gpui_panestate_empty_gerbers)
                "Split" -> SplitTab(thread, files, board, sheetPick, sheetInstance, sheetNameHint, standaloneRoot, activeSheets, { id, hint -> openSheet(id, hint) })
                "Diff" -> DiffTab(thread)
                "Review" -> ReviewTab(thread)
                "Mech" -> MechTab(thread, target?.path?.takeIf { target?.tab == "Mech" })
                "System" -> SystemTab(files?.systems, { rel -> target = Target("Mech", rel); tab = "Mech"; railState = railState.onLocalSelect() }) { rel ->
                    target = Target("Board", rel)
                    files?.let { selectBoard(rel, it) }
                    tab = "Board"
                    railState = railState.onLocalSelect()
                }
                "Files" -> FilesTab(
                    thread,
                    if (fx == "kicad_pcb" || fx == "kicad_sch" || fx == "pcbdoc" || fx == "schdoc") "" else file,
                    line,
                    refreshKey = "${liveThread?.state.orEmpty()}|${liveThread?.updatedAt ?: 0L}",
                    onListingChanged = { filesListingSig = it },
                ) { t ->
                    target = t
                    sheetPick = ""
                    sheetInstance = ""
                    sheetNameHint = ""
                    standaloneRoot = ""
                    files?.let { selectBoard(t.path, it) }
                    tab = t.tab
                    railState = railState.onLocalSelect()
                }
                "Browser" -> BrowserTab(thread, back)
                "" -> Box(Modifier.fillMaxSize())
                else -> BrowserTab(thread, back)
            }
        }
    }
}

/** The project's multi-board systems as a list. A press opens a board, or the 3D assembly on the Mech tab. */
@Composable
private fun SystemTab(systems: List<BoardSystem>?, openAssembly: (String) -> Unit, open: (String) -> Unit) {
    if (systems == null) { CircularProgressIndicator(Modifier.padding(24.dp)); return }
    if (systems.isEmpty()) { DText(Msg.hub_view_system_none, dcs.onSurfaceVariant, 14, Modifier.padding(24.dp).testTag("system.none"), lines = 4); return }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).testTag("system.list")) {
        systems.forEachIndexed { i, s ->
            DLine()
            Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp)) {
                DText(s.title, dcs.onSurface, 15, bold = true, lines = 2)
                DMono(s.paths, dcs.onSurfaceVariant, 11, lines = 3)
                ViewerSystem.troubles(s).forEach { DText(it, dwarn, 13, Modifier.padding(top = 6.dp), lines = 6) }
                if (s.boards.isEmpty() && s.unread.isEmpty()) DText(Msg.gpui_c_system_no_boards, dcs.onSurfaceVariant, 13, Modifier.padding(top = 6.dp), lines = 2)
            }
            if (s.asmRel.isNotEmpty()) Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable { openAssembly(s.asmRel) }.padding(horizontal = 12.dp, vertical = 8.dp).testTag("system.$i.assembly"),
                verticalAlignment = Alignment.CenterVertically,
            ) { DText(Msg.gpui_c_system_assembly, dcs.primary, 14, bold = true, lines = 1) }
            s.boards.forEach { b ->
                val note = ViewerSystem.note(b)
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(enabled = b.opens) { open(b.rel) }.padding(horizontal = 12.dp, vertical = 8.dp).testTag(b.rowTag(i)),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Column(Modifier.weight(1f)) {
                        DText(b.name, if (b.opens) dcs.onSurface else dcs.onSurfaceVariant, 14, lines = 2)
                        if (b.path.isNotEmpty()) DMono(b.path, dcs.onSurfaceVariant, 11, lines = 3)
                    }
                    if (note.isNotEmpty()) DText(note, if (b.missing) dwarn else dcs.onSurfaceVariant, 12, Modifier.widthIn(max = 140.dp), lines = 3)
                }
            }
        }
    }
}

/** Compact badge rendered right of a phone viewer tab label: 6dp dot when text is empty,
 *  solid filled pill for bad/ok, outlined pill for warn (greyscale-distinct from bad), tinted+bordered for accent. */
@Composable
internal fun ViewerRailBadgeChip(badge: ViewerRailBadge, activeTab: Boolean) {
    val toneColor = when (badge.tone) {
        "bad" -> dcs.error
        "warn" -> dwarn
        "ok" -> dok
        "dim" -> dfaint
        else -> if (activeTab) dcs.onPrimary else dcs.primary
    }
    if (badge.isDot) {
        Box(
            Modifier
                .size(6.dp)
                .background(if (activeTab && badge.tone == "accent") dcs.onPrimary else toneColor, CircleShape)
        )
        return
    }
    val shape = RoundedCornerShape(4.dp)
    val bg: Color
    val fg: Color
    val borderColor: Color
    val borderWidth: androidx.compose.ui.unit.Dp
    when (badge.tone) {
        "bad", "ok" -> {
            bg = toneColor; fg = Color.White; borderColor = toneColor; borderWidth = 1.dp
        }
        "warn" -> {
            bg = if (activeTab) dcs.primary else dcs.surfaceVariant
            fg = if (activeTab) dcs.onPrimary else toneColor
            borderColor = if (activeTab) dcs.onPrimary else toneColor
            borderWidth = 1.2.dp
        }
        "dim" -> {
            bg = dcs.surface; fg = dfaint; borderColor = dcs.outlineVariant; borderWidth = 1.dp
        }
        else -> {
            bg = toneColor.copy(alpha = 0.16f); fg = toneColor; borderColor = toneColor.copy(alpha = 0.55f); borderWidth = 1.dp
        }
    }
    Box(
        Modifier
            .defaultMinSize(minWidth = 16.dp, minHeight = 15.dp)
            .background(bg, shape)
            .border(borderWidth, borderColor, shape)
            .padding(horizontal = 4.dp, vertical = 1.dp),
        contentAlignment = Alignment.Center,
    ) {
        DMono(badge.text, fg, 10, bold = true)
    }
}

/** A board's name (its file's stem) and the folder it is in, from the hub's label (`Nodes/NodeGimbal/X/X`): the name always shows whole. */
internal fun boardName(label: String): Pair<String, String> = label.substringAfterLast('/') to label.substringBeforeLast('/', "")

/** The board on show, its name whole and its folder under it; a press opens every board of the project in a sheet (two lines each, the one on show ticked,
 *  a search over them when there are many), as the desktop's Boards menu. */
@Composable
private fun BoardPicker(boards: List<DataClient.BoardRow>, on: DataClient.BoardRow, pick: (DataClient.BoardRow) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val (name, folder) = boardName(on.label)
    PickerHead(Msg.android_viewer_board, name, folder, "viewer.boards") { open = true }
    if (open) PickerSheet(Msg.android_viewer_boards, close = { open = false }, search = boards.size > 6) { q ->
        boards.filter { q.isBlank() || it.label.contains(q.trim(), ignoreCase = true) }.forEach { b ->
            val (n, f) = boardName(b.label)
            PickerRow(n, listOfNotNull(f.ifEmpty { null }, if (b.default) Msg.gpui_c_boards_default else null).joinToString(" · "), b.value == on.value, 0, "viewer.board.${b.value}") { open = false; pick(b) }
        }
    }
}

/** Live schematic sheet trees owned by a connection, keyed per project root.
 *  Each root tracks its own overlapping watch burst independently so a pending watch on root B never blocks a restarted root A (gen resetting to 1). */
internal data class SheetRootTree(
    val gen: Long = 0L,
    val rows: List<DataClient.Sheet> = emptyList(),
    val inFlight: Int = 0,
    val overlapped: Boolean = false,
    val burstGen: Long = 0L,
    val lastWatchAtMs: Long = 0L,
)

internal data class SheetHierarchyState(
    val byRoot: Map<String, SheetRootTree> = emptyMap(),
    val latestRoot: String = "",
) {
    val latestRows: List<DataClient.Sheet> get() = byRoot[latestRoot]?.rows.orEmpty()

    companion object {
        internal const val STALE_GEN_WINDOW_MS = 10_000L
    }

    private fun rootKey(projectRoot: String): String = projectRoot.replace('\\', '/').trimEnd('/')

    /** Record that Android started a schematic/split watch for [projectRoot] expecting a `sheets` frame. */
    fun onWatchStarted(projectRoot: String, nowMs: Long = System.currentTimeMillis()): SheetHierarchyState {
        val key = rootKey(projectRoot)
        val existing = byRoot[key] ?: SheetRootTree()
        val activeFlight = if (existing.inFlight > 0 && (nowMs - existing.lastWatchAtMs) in 0L until STALE_GEN_WINDOW_MS) existing.inFlight else 0
        val updated = if (activeFlight == 0) {
            existing.copy(inFlight = 1, overlapped = false, burstGen = 0L, lastWatchAtMs = nowMs)
        } else {
            existing.copy(inFlight = activeFlight + 1, overlapped = true, lastWatchAtMs = nowMs)
        }
        val nextMap = LinkedHashMap(byRoot)
        nextMap[key] = updated
        while (nextMap.size > 16) nextMap.remove(nextMap.keys.first())
        return copy(byRoot = nextMap)
    }

    /** Record that a started schematic/split watch for [projectRoot] failed before delivering a `sheets` frame. */
    fun onWatchFailed(projectRoot: String): SheetHierarchyState {
        val key = rootKey(projectRoot)
        val existing = byRoot[key] ?: return this
        val nextFlight = (existing.inFlight - 1).coerceAtLeast(0)
        val updated = if (nextFlight == 0) {
            existing.copy(inFlight = 0, overlapped = false, burstGen = 0L)
        } else {
            existing.copy(inFlight = nextFlight)
        }
        val nextMap = LinkedHashMap(byRoot)
        nextMap[key] = updated
        return copy(byRoot = nextMap)
    }

    fun receive(
        slot: String,
        projectRoot: String,
        genStr: String,
        rowsText: String,
        boxesText: String = "",
        refsText: String = "",
        nowMs: Long = System.currentTimeMillis(),
    ): SheetHierarchyState {
        if (slot.isNotEmpty()) return this
        val nextGen = genStr.toLongOrNull() ?: return this
        val key = rootKey(projectRoot)
        val existing = byRoot[key]
        val burstActive = existing != null && existing.overlapped && existing.inFlight > 0 &&
            (nowMs - existing.lastWatchAtMs) in 0L until STALE_GEN_WINDOW_MS
        val nextFlight = if (existing != null && existing.inFlight > 0) existing.inFlight - 1 else 0
        val keepBurst = burstActive && nextFlight > 0
        if (burstActive && existing.burstGen > 0L && nextGen < existing.burstGen) {
            val nextMap = LinkedHashMap(byRoot)
            nextMap[key] = if (keepBurst) existing.copy(inFlight = nextFlight)
            else existing.copy(inFlight = 0, overlapped = false, burstGen = 0L)
            return copy(byRoot = nextMap)
        }
        val nextMap = LinkedHashMap(byRoot)
        nextMap.remove(key)
        val nextBurstGen = if (keepBurst) maxOf(existing?.burstGen ?: 0L, nextGen) else 0L
        nextMap[key] = SheetRootTree(
            gen = nextGen,
            rows = parseSheetRows(rowsText, boxesText, refsText),
            inFlight = nextFlight,
            overlapped = keepBurst,
            burstGen = nextBurstGen,
            lastWatchAtMs = existing?.lastWatchAtMs ?: 0L,
        )
        while (nextMap.size > 16) nextMap.remove(nextMap.keys.first())
        return SheetHierarchyState(byRoot = nextMap, latestRoot = key)
    }

    /** Reset generation floors and in-flight burst state (e.g. on stopWatch or fleet peer reconnect). */
    fun resetGenerations(): SheetHierarchyState =
        copy(byRoot = byRoot.mapValues { (_, v) -> v.copy(gen = 0L, inFlight = 0, overlapped = false, burstGen = 0L) })

    fun sheetsFor(projectRoot: String, topSheet: String = ""): List<DataClient.Sheet> {
        val key = rootKey(projectRoot)
        val rows = byRoot[key]?.rows
            ?: (if (key.isNotEmpty() && byRoot.size == 1) byRoot[""]?.rows else null)
            ?: return emptyList()
        if (rows.isEmpty()) return emptyList()
        if (topSheet.isNotEmpty()) {
            val firstFile = rows.firstOrNull()?.file.orEmpty()
            if (!sheetFileMatches(firstFile, topSheet, projectRoot)) return emptyList()
        }
        return rows
    }
}

/** Preserve a standalone schematic's root file across child navigation when opened from Files (whether or not the project also has a board/top schematic). */
internal fun resolveNextStandaloneRoot(
    currentStandaloneRoot: String,
    rawTargetSch: String,
    topSch: String,
    activeSheets: List<DataClient.Sheet>,
    root: String,
): String = when {
    currentStandaloneRoot.isNotEmpty() -> currentStandaloneRoot
    rawTargetSch.isNotEmpty() && activeSheets.isNotEmpty() && !sheetFileMatches(activeSheets.first().file, topSch, root) -> activeSheets.first().file
    rawTargetSch.isNotEmpty() && (topSch.isEmpty() || activeSheets.isEmpty()) -> normalizeWatchPath(rawTargetSch, root)
    else -> ""
}

/** Resolve the active sheet tree for the Schematic/Split viewer, preventing a board's tree from being misapplied to an unrelated file opened from Files. */
internal fun resolveActiveSheets(
    hierarchy: SheetHierarchyState,
    projectRoot: String,
    topSch: String,
    targetSch: String = "",
    standaloneRoot: String = "",
): List<DataClient.Sheet> {
    if (projectRoot.isEmpty()) return emptyList()
    if (targetSch.isNotEmpty()) {
        val rows = hierarchy.sheetsFor(projectRoot, "")
        return if (rows.any { sheetFileMatches(it.file, targetSch, projectRoot) }) rows else emptyList()
    }
    if (standaloneRoot.isNotEmpty()) {
        return hierarchy.sheetsFor(projectRoot, standaloneRoot)
    }
    return hierarchy.sheetsFor(projectRoot, topSch)
}

internal fun isAbsSheetPath(path: String): Boolean {
    val p = path.replace('\\', '/')
    return p.startsWith("/") || (p.length >= 3 && p[0].isLetter() && p[1] == ':' && p[2] == '/')
}

/** Normalize a watch/sheet path against [root] the same way the host (`data/ext.rs`) resolves relative paths. */
internal fun normalizeWatchPath(path: String, root: String): String {
    if (path.isEmpty()) return ""
    val norm = path.replace('\\', '/')
    if (isAbsSheetPath(norm) || root.isEmpty()) return norm
    return "${root.replace('\\', '/').trimEnd('/')}/${norm.trimStart('/')}"
}

/** Resolve a schematic's `file=` reference (Unix/Windows absolute, or relative including legitimate in-project `..`) to a clean normalized path inside [root]. */
internal fun resolveProjectSheetPath(rawFile: String, currentFile: String, root: String = ""): String? {
    val norm = rawFile.trim().replace('\\', '/')
    if (norm.isEmpty() || norm.contains('\u0000')) return null
    val joined = if (isAbsSheetPath(norm)) {
        norm
    } else {
        val absCur = normalizeWatchPath(currentFile, root)
        val baseDir = absCur.substringBeforeLast('/', "")
        when {
            baseDir.isNotEmpty() -> "$baseDir/$norm"
            root.isNotEmpty() -> "${root.replace('\\', '/').trimEnd('/')}/${norm.trimStart('/')}"
            else -> norm
        }
    }
    val prefix = when {
        joined.startsWith("//") -> "//"
        joined.startsWith("/") -> "/"
        joined.length >= 3 && joined[0].isLetter() && joined[1] == ':' && joined[2] == '/' -> joined.substring(0, 3)
        else -> ""
    }
    val rest = joined.substring(prefix.length)
    val stack = ArrayList<String>()
    for (seg in rest.split('/')) {
        when (seg) {
            "", "." -> {}
            ".." -> {
                if (stack.isEmpty()) return null
                stack.removeAt(stack.lastIndex)
            }
            else -> stack.add(seg)
        }
    }
    if (stack.isEmpty()) return null
    val cleaned = prefix + stack.joinToString("/")
    if (root.isNotEmpty()) {
        val normRoot = root.replace('\\', '/').trimEnd('/')
        if (cleaned != normRoot && !cleaned.startsWith("$normRoot/")) return null
    }
    return cleaned
}

/** The file of a sheet row's id (`file|ordinal`), a plain path as it is: an id whose row is gone from the tree still opens its file. */
internal fun sheetFileOf(idOrPath: String): String =
    idOrPath.substringBeforeLast('|').takeIf { it.endsWith(".kicad_sch") && idOrPath.drop(it.length + 1).toIntOrNull() != null } ?: idOrPath

internal fun sheetFileMatches(sheetFile: String, path: String, root: String = ""): Boolean {
    if (path.isEmpty() || sheetFile.isEmpty()) return false
    val normSheet = sheetFile.replace('\\', '/')
    val normPath = normalizeWatchPath(path, root)
    return normSheet == normPath || normSheet == path.replace('\\', '/')
}

/** Parse a `sheets` message (`depth TAB cycle TAB name TAB file` per line) plus optional per-parent `boxes` (mm) and `refs`,
 *  assigning distinct pre-order ordinals for multi-instance sheets (matching iOS DSheet.rows). */
internal fun parseSheetRows(rows: String, boxes: String = "", refs: String = ""): List<DataClient.Sheet> {
    fun table(text: String): Map<String, List<String>> {
        if (text.isEmpty()) return emptyMap()
        val out = HashMap<String, List<String>>()
        for (line in text.lines()) {
            if (line.isEmpty()) continue
            val fields = line.split('\t')
            if (fields.isNotEmpty() && fields[0].isNotEmpty()) out[fields[0]] = fields.drop(1)
        }
        return out
    }
    val rectangles = table(boxes)
    val refNames = table(refs).mapValues { (_, vals) -> vals.filter { it.isNotEmpty() }.toSet() }
    val result = ArrayList<DataClient.Sheet>()
    val stack = ArrayList<Pair<String, Int>>()
    for (line in rows.lines()) {
        val f = line.split('\t')
        if (f.size < 4) continue
        val depth = f[0].toIntOrNull() ?: continue
        if (depth < 0 || depth > stack.size) continue
        while (stack.size > depth) stack.removeAt(stack.lastIndex)
        val rawFile = f[3]
        val file = resolveProjectSheetPath(rawFile, "", "") ?: rawFile.replace('\\', '/')
        var box = ""
        if (depth > 0) {
            val (parentFile, nextIdx) = stack[depth - 1]
            box = rectangles[parentFile]?.getOrNull(nextIdx).orEmpty()
            stack[depth - 1] = parentFile to (nextIdx + 1)
        }
        val row = DataClient.Sheet(
            depth = depth,
            cycle = f[1] == "1",
            name = f[2],
            file = file,
            ordinal = result.size,
            box = box,
            refs = refNames[rawFile].orEmpty(),
        )
        stack.add(rawFile to 0)
        result.add(row)
    }
    return result
}

/** The active sheet row for [path] and optional per-instance [instanceId] or [nameHint] (distinguishing repeated sheet files like 4x channel.kicad_sch). */
internal fun activeSheet(
    sheets: List<DataClient.Sheet>,
    path: String,
    instanceId: String = "",
    root: String = "",
    nameHint: String = "",
): DataClient.Sheet =
    sheets.firstOrNull { it.id == instanceId && (path.isEmpty() || sheetFileMatches(it.file, path, root)) }
        ?: (if (nameHint.isNotEmpty()) sheets.firstOrNull { !it.cycle && it.name == nameHint && sheetFileMatches(it.file, path, root) } else null)
        ?: sheets.firstOrNull { !it.cycle && sheetFileMatches(it.file, path, root) }
        ?: sheets.firstOrNull { sheetFileMatches(it.file, path, root) }
        ?: sheets.first()

/** Immediate parent sheet of [current] in pre-order [sheets], or null at depth 0. */
internal fun parentSheet(sheets: List<DataClient.Sheet>, current: DataClient.Sheet): DataClient.Sheet? {
    if (current.depth <= 0) return null
    val idx = sheets.indexOfFirst { it.id == current.id }.takeIf { it >= 0 } ?: return null
    for (j in idx - 1 downTo 0) {
        if (sheets[j].depth < current.depth) return sheets[j]
    }
    return null
}

/** Direct non-cycle child sheets of the active sheet for [currentFile] / [instanceId]. */
internal fun childSheetsOf(
    sheets: List<DataClient.Sheet>,
    currentFile: String,
    instanceId: String = "",
    root: String = "",
    nameHint: String = "",
): List<DataClient.Sheet> {
    if (sheets.isEmpty()) return emptyList()
    val idx = if (currentFile.isEmpty()) 0 else {
        sheets.indexOfFirst { it.id == instanceId && sheetFileMatches(it.file, currentFile, root) }.takeIf { it >= 0 }
            ?: (if (nameHint.isNotEmpty()) sheets.indexOfFirst { !it.cycle && it.name == nameHint && sheetFileMatches(it.file, currentFile, root) }.takeIf { it >= 0 } else null)
            ?: sheets.indexOfFirst { !it.cycle && sheetFileMatches(it.file, currentFile, root) }
    }
    if (idx < 0) return emptyList()
    val depth = sheets[idx].depth
    val out = ArrayList<DataClient.Sheet>()
    for (i in idx + 1 until sheets.size) {
        val row = sheets[i]
        if (row.depth <= depth) break
        if (row.depth == depth + 1 && !row.cycle) out.add(row)
    }
    return out
}

/** Hit-test boxes (micrometres) for direct child sheet symbols of [currentFile]. */
internal fun sheetHitsFor(
    sheets: List<DataClient.Sheet>,
    currentFile: String,
    instanceId: String = "",
    root: String = "",
    nameHint: String = "",
): List<SheetHit> = childSheetsOf(sheets, currentFile, instanceId, root, nameHint).mapNotNull { child ->
    val coords = child.box.trim().split(Regex("\\s+")).mapNotNull { it.toFloatOrNull() }
    if (coords.size != 4) null else SheetHit(
        id = child.id,
        box = floatArrayOf(
            minOf(coords[0], coords[2]) * 1000f,
            minOf(coords[1], coords[3]) * 1000f,
            maxOf(coords[0], coords[2]) * 1000f,
            maxOf(coords[1], coords[3]) * 1000f,
        ),
    )
}

/** The schematic's sheet on show (the hub's `sheets`, top first); a press opens the hierarchy in a sheet, each indented by its depth.
 *  A search (more than 10 sheets, as the desktop's) keeps the sheets whose name has every word, flat, each under its parent path. */
@Composable
private fun SheetPicker(
    sheets: List<DataClient.Sheet>,
    path: String,
    instanceId: String = "",
    root: String = "",
    nameHint: String = "",
    pick: (DataClient.Sheet) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    val on = activeSheet(sheets, path, instanceId, root, nameHint)
    val parent = parentSheet(sheets, on)
    PickerHead(
        what = Msg.android_viewer_sheet,
        name = on.name,
        sub = Msg.android_viewer_sheets_n(sheets.size),
        tag = "viewer.sheets",
        leadingAction = parent?.let { p ->
            {
                Box(
                    Modifier.size(36.dp).clip(dShape).clickable { pick(p) }.testTag("viewer.sheets.up"),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Default.ArrowUpward, p.name, tint = dcs.primary, modifier = Modifier.size(18.dp))
                }
            }
        },
    ) { open = true }
    if (open) PickerSheet(Msg.android_viewer_sheets, close = { open = false }, search = sheets.size > 10) { q ->
        val words = q.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
        sheets.forEachIndexed { i, sh ->
            if (words.any { !sh.name.contains(it, ignoreCase = true) }) return@forEachIndexed
            val up = if (words.isEmpty()) "" else sheetPath(sheets, i)
            PickerRow(sh.name, up.ifEmpty { sh.file.substringAfterLast('/') }, sh.id == on.id, if (words.isEmpty()) sh.depth else 0, "viewer.sheet.${sh.ordinal}.${sh.file.substringAfterLast('/')}") { open = false; pick(sh) }
        }
    }
}

/** The sheets above row [i] (its parent's name, theirs...), outermost first, without the top sheet: "Power / Regulators" (the desktop's sheets.rs `path`). */
internal fun sheetPath(sheets: List<DataClient.Sheet>, i: Int): String {
    var d = sheets.getOrNull(i)?.depth ?: return ""
    val up = mutableListOf<String>()
    for (j in i - 1 downTo 0) { val s = sheets[j]; if (s.depth < d) { d = s.depth; if (d == 0) break; up.add(s.name) } }
    return up.reversed().joinToString(" / ")
}

/** The bar a picker shows on the page: compact tonal row with label pill, title, and dropdown chevron. */
@Composable
private fun PickerHead(
    what: String,
    name: String,
    sub: String,
    tag: String,
    leadingAction: (@Composable () -> Unit)? = null,
    press: () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 44.dp)
            .background(dcs.surfaceContainerLow)
            .clickable(onClick = press)
            .padding(horizontal = 12.dp, vertical = 6.dp)
            .testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (leadingAction != null) {
            leadingAction()
        }
        Box(
            Modifier
                .clip(RoundedCornerShape(6.dp))
                .background(dcs.surfaceContainerHigh)
                .padding(horizontal = 7.dp, vertical = 3.dp),
        ) {
            Text(streamed(what), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp, fontWeight = FontWeight.Medium, maxLines = 1)
        }
        Column(Modifier.weight(1f)) {
            Text(streamed(name), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            if (sub.isNotEmpty()) {
                Text(streamed(sub), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            }
        }
        Icon(Icons.Default.KeyboardArrowDown, Msg.android_viewer_change, tint = dcs.onSurfaceVariant, modifier = Modifier.size(20.dp))
    }
    HorizontalDivider(thickness = 0.5.dp, color = dcs.outlineVariant.copy(alpha = 0.55f))
}

/** A picker's list in a sheet from the bottom: its title and Done, a search field when asked, the rows. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PickerSheet(title: String, close: () -> Unit, search: Boolean, rows: @Composable (String) -> Unit) {
    var q by remember { mutableStateOf("") }
    ModalBottomSheet(onDismissRequest = close, shape = dShapeSheet, containerColor = dcs.surfaceContainerLow, dragHandle = null, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(.75f)) {
            Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(streamed(title), color = dcs.onSurface, fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                DText(Msg.android_done, dcs.primary, 15, Modifier.clip(dShape).clickable(onClick = close).padding(horizontal = 10.dp, vertical = 8.dp).testTag("picker.done"), bold = true, lines = 1)
            }
            if (search) DField(q, { q = it }, Msg.android_viewer_find, Modifier.padding(horizontal = 16.dp, vertical = 6.dp).testTag("picker.find"))
            HorizontalDivider(thickness = 0.5.dp, color = dcs.outlineVariant.copy(alpha = 0.55f))
            Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(bottom = 16.dp)) { rows(q) }
        }
    }
}

@Composable
private fun PickerRow(name: String, sub: String, on: Boolean, depth: Int, tag: String, press: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .background(if (on) dcs.primary.copy(alpha = 0.12f) else Color.Transparent)
            .clickable(onClick = press)
            .heightIn(min = 50.dp)
            .padding(start = (16 + 14 * depth.coerceAtMost(6)).dp, end = 16.dp, top = 8.dp, bottom = 8.dp)
            .testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(streamed(name), color = if (on) dcs.primary else dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium, maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            if (sub.isNotEmpty()) Text(streamed(sub), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        }
        if (on) {
            Icon(Icons.Default.Check, null, tint = dcs.primary, modifier = Modifier.size(18.dp))
        }
    }
}

// ---- Board, Schematic and 3D: the hub's plot, drawn by the GPU view
@Composable
private fun PlotTab(
    thread: DThread,
    kind: String,
    path: String,
    has: Boolean,
    none: String,
    tree: String = "",
    cover: Int = 0,
    sheets: List<DataClient.Sheet> = emptyList(),
    currentFile: String = path,
    sheetInstance: String = "",
    sheetNameHint: String = "",
    root: String = "",
    onSheet: (String, String) -> Unit = { _, _ -> },
) {
    // Menu and layer replies belong to the drawing that requested them.
    val scope = key(thread.id, kind, path) { rememberCoroutineScope() }
    val three = kind == "3d"
    val head = if (three) "2|" else if (kind == "schematic") "1|" else "0|"
    var error by remember(thread.id, kind, path) { mutableStateOf("") }
    var info by remember(thread.id, kind, path) { mutableStateOf("") }
    var picked by remember(thread.id, kind, path) { mutableStateOf("") }
    var lit by remember(thread.id, kind, path) { mutableStateOf(emptyList<String>()) } // the tapped piece's part and net, lit (the cross-probe)
    var layers by remember(thread.id, kind, path) { mutableStateOf<DataClient.Layers?>(null) }
    var refs by remember(thread.id, kind, path) { mutableStateOf<List<DataClient.Ref>?>(null) }
    var comparing by remember(thread.id, kind, path) { mutableStateOf("") }
    var menu by remember(thread.id, kind, path) { mutableStateOf(false) }
    var boxed by remember(thread.id, kind, path) { mutableStateOf<Boxed?>(null) }
    LaunchedEffect(thread.id, kind, path, has, DataClient.conn == DataClient.Conn.ONLINE) {
        if (!has) return@LaunchedEffect
        error = ""; layers = null; refs = null; comparing = ""; info = ""; picked = ""; lit = emptyList()
        runCatching { DataClient.watch(thread.id, kind, path, tree = tree, root = root) }.onFailure { error = it.message ?: "" }
    }
    val plots = DataClient.plots
    val frame = plots.frame?.takeIf { it.key.startsWith(if (three) "0|" else head) }
    val mesh = if (three) plots.mesh?.takeIf { it.key.startsWith("2|") } else null
    val parts = if (three && mesh != null) plots.parts.parts?.takeIf { it.key == mesh.key } else null
    val bg = dcs.background.toArgb() and 0xFFFFFF
    val layersPresent = remember(frame) { frame?.chunks?.map { it.layer }?.distinct().orEmpty() }
    val bits = remember(layersPresent) { layersPresent.filter { it in 0..30 }.fold(0) { a, l -> a or (1 shl l) } }
    val layerKind = if (kind == "gerbers") "board" else kind
    // a press: the hub answers what it does; a comparison on show keeps its marks to the active layer
    val act = { action: String, value: String -> scope.launch {
        val r = runCatching { DataClient.layers(layerKind, bits, layers?.own ?: 0, layers?.focus.orEmpty(), action, value) }.getOrNull() ?: return@launch
        val moved = (layers?.bits ?: 0) != r.bits
        layers = r
        if (moved && comparing.isNotEmpty()) runCatching { DataClient.compare(thread.id, layerKind, comparing, r.bits, path) }
        Unit
    }; Unit }
    LaunchedEffect(thread.id, kind, path, bits) { if (!three && bits != 0 && DataClient.has("layers")) act("", "") }
    // a management row (a BOM line, a finding) lights its parts here, through the hub's probe of the plot on show
    val asked = DataClient.lightRefs
    var goTo by remember { mutableStateOf(DataClient.goToRefs to emptyList<String>()) }   // a BOM row's tap (its count) and its parts: the view centres on them
    LaunchedEffect(asked, frame?.key, DataClient.goToRefs) {
        val k = frame?.key ?: return@LaunchedEffect
        if (three) return@LaunchedEffect
        lit = asked.flatMap { r -> runCatching { DataClient.probe(k, "ref", r) }.getOrDefault(emptyList()) }.distinct()
        if (DataClient.goToRefs != goTo.first) goTo = DataClient.goToRefs to lit
        if (BuildConfig.DEBUG) android.util.Log.i("bpview", "$kind: lit ${asked.joinToString(",")} -> ${lit.size}")
    }
    val off = layers?.off ?: 0; val dim = layers?.dim ?: 0; val lift = layers?.lift ?: 255
    // debug builds: what is on show, by the hub's keys, to logcat (tag bpview; the switch test reads it: an interop view's semantics do not reach uiautomator)
    val onShow = listOfNotNull(frame?.key, mesh?.takeIf { it.mesh != null }?.key).joinToString(" + ").ifEmpty { "nothing" }
    if (BuildConfig.DEBUG) LaunchedEffect(onShow) { android.util.Log.i("bpview", "$kind: $onShow") }
    val vbg = viewerBackdrop()   // the 3D background: the setting, or the theme's (redraws when either changes)
    val aeLight = !appDark()
    var surfaceRef by remember(thread.id, kind, path) { mutableStateOf<PlotSurface?>(null) }
    val orbitHolder = remember(thread.id, kind, path) { mutableStateOf(Orbit().preset(ViewPreset.ISO)) }
    var activePreset by remember(thread.id, kind, path) { mutableStateOf<ViewPreset?>(ViewPreset.ISO) }
    var orthographic by remember(thread.id, kind, path) { mutableStateOf(false) }
    var shadingMode by remember(thread.id, kind, path) { mutableStateOf(ShadingMode.SHADED) }
    var hiddenBodies by remember(thread.id, kind, path) { mutableStateOf(emptySet<Int>()) }
    var hudCollapsed by remember(thread.id, kind, path) { mutableStateOf(false) }
    var drawnFam by remember(thread.id, kind, path) { mutableStateOf<String?>(null) }
    if (BuildConfig.DEBUG) LaunchedEffect(drawnFam) { drawnFam?.let { android.util.Log.i("bpview", "$kind drew: $it") } }
    val sheetHits = remember(kind, sheets, currentFile, sheetInstance, sheetNameHint, root, frame?.key, frame?.none) {
        if (kind == "schematic" && frame != null && frame.none.isEmpty()) sheetHitsFor(sheets, currentFile, sheetInstance, root, sheetNameHint) else emptyList()
    }
    val onSheetNow by rememberUpdatedState(onSheet)
    // the modes: what one finger does, and the marks for the thread (MarkLayer.kt)
    val markable = comparing.isEmpty() && canMark(thread)
    val markKey = if (!markable) "" else if (three) mesh?.takeIf { it.mesh != null }?.key.orEmpty() else frame?.takeIf { it.none.isEmpty() }?.key.orEmpty()
    val hand = rememberHand(thread.id, markKey, kind + path)
    hand.surface = surfaceRef
    hand.boxes = markable && (kind == "board" || kind == "schematic") && DataClient.has("boxSelect")
    hand.covered = boxed != null || info.isNotEmpty() || menu || refs != null
    hand.onBox = { r -> scope.launch { boxPlot(hand, r, kind, markKey, shownFile(path, kind, root), layers)?.let { b -> boxed = b; lit = b.lit; info = ""; picked = "" } } }
    LaunchedEffect(hand.mode) { if (hand.mode.tool != null) { menu = false; refs = null; info = ""; picked = ""; lit = emptyList() }; if (hand.mode != ViewerMode.SELECT) { boxed = null; hand.marquee = null } }
    val send: suspend (MarkDraft) -> Unit = { d ->
        if (kind == "board" || kind == "schematic") sendMarks(hand, d, markKey, thread.id, layers, aeLight)
        else sendMarkedPicture(hand, d, thread.id, if (three) "3D view" else "Gerber files", path)
    }
    val gone = coversLastDrawing(three, frame)
    LaunchedEffect(gone) { if (gone) { info = ""; picked = ""; lit = emptyList(); boxed = null; hand.marquee = null } } // its card would open a sheet of a drawing that is not there
    ViewerFrame(hand, if (has && (frame != null || mesh != null)) ViewerMode.main(markable, markKey.isNotEmpty()) else emptyList(), three, send, Modifier.background(dcs.background)) {
        AndroidView(factory = { PlotSurface(it).also { s -> s.defaultBg(bg); surfaceRef = s } }, modifier = Modifier.fillMaxSize().testTag("viewer.surface"), onRelease = { it.releaseGl(); if (surfaceRef === it) surfaceRef = null }, update = { s ->
            surfaceRef = s
            s.defaultBg(bg); s.hand = hand
            s.onDrawn = { fam -> drawnFam = fam }
            s.bindSource(thread.id + "\u0000" + kind + "\u0000" + path)
            s.setThree(three)
            s.backdrop(vbg)
            s.onOrbitBasisChanged = { o -> orbitHolder.value = o }
            s.onPresetChanged = { p -> activePreset = p }
            s.onError = { msg -> error = msg }
            if (three) {
                s.setOrthographic(orthographic)
                s.setShadingMode(shadingMode)
                s.setHiddenBodies(hiddenBodies)
            }
            s.sheetHits = sheetHits
            s.onSheet = { id ->
                info = ""; picked = ""; lit = emptyList(); s.mark("")
                onSheetNow(id, "")
            }
            // The canvas has already resolved overlapping pieces. A miss deselects.
            s.onPick = { p ->
                if (p == null || frame == null || frame.none.isNotEmpty()) { info = ""; picked = ""; lit = emptyList(); s.mark("") }
                else {
                    val (at, idx) = p
                    val f = frame
                    val wantPick = "$at,$idx"
                    picked = wantPick; lit = emptyList(); s.mark(wantPick)
                    scope.launch {
                        val got = runCatching { DataClient.info(f.key, at, idx) }.getOrDefault("").ifEmpty { Msg.android_viewer_piece(wantPick) }
                        if (DataClient.plots.frame?.key == f.key && DataClient.plots.frame?.at == f.at && picked == wantPick) {
                            info = got
                            val light = Probe.light(got, listOf(f.key))[f.key].orEmpty()
                            if (DataClient.plots.frame?.key == f.key && DataClient.plots.frame?.at == f.at && picked == wantPick) {
                                lit = light
                            }
                        }
                    }
                }
            }
            if (frame != null && frame.none.isEmpty()) s.show(frame, AeTheme.background(aeLight, frame.key), 0x1f6f43, AeTheme.look(aeLight, frame.key))
            s.mark(picked) // closing the card deselects
            s.markAll(lit)
            s.cover(cover)
            s.goTo(goTo.first, goTo.second)
            if (three) { s.mesh(mesh); s.parts(parts) }
            if (s.renderer.off != off || s.renderer.dim != dim || s.renderer.lift != lift) { s.renderer.off = off; s.renderer.dim = dim; s.renderer.lift = lift; s.requestRender() }
        })
        val waitingDraw = waitingForFirstDraw(three, frame, drawnFam)
        if ((!three && (frame == null || waitingDraw)) || gone || (three && mesh?.mesh == null && frame == null)) {
            DrawingCover()
        }
        val say = when {
            !has -> none
            error.isNotEmpty() -> error
            frame != null && frame.none.isNotEmpty() -> frame.none
            three && mesh != null && !mesh.decoding && !mesh.rough && mesh.none.isNotEmpty() -> mesh.none
            else -> ""
        }
        if (frame?.badReference == true) PlotRetry(frame, Modifier.align(Alignment.Center))
        else if (say.isNotEmpty() && three && mesh?.mesh != null) DMono(Tr.t(say), dcs.onSurfaceVariant, 11, Modifier.align(Alignment.TopStart).padding(8.dp).background(dcs.surfaceVariant.copy(alpha = 0.85f)).padding(8.dp).testTag("viewer.note"))
        else if (say.isNotEmpty()) DMono(Tr.t(say), dcs.onSurfaceVariant, 12, Modifier.align(Alignment.Center).padding(24.dp), lines = 4)
        else if (three && (mesh?.mesh == null || mesh.decoding)) Loading(Msg.android_viewer_loading3d, Modifier.align(Alignment.Center))
        else if (!three && (frame == null || waitingDraw)) CircularProgressIndicator(Modifier.align(Alignment.Center))
        val progress = parts?.label.orEmpty()
        if (progress.isNotEmpty() && mesh?.mesh != null) DMono(Tr.t(progress), dcs.onSurfaceVariant, 11, Modifier.align(Alignment.BottomStart).padding(8.dp).background(dcs.surfaceVariant.copy(alpha = 0.85f)).padding(horizontal = 8.dp, vertical = 4.dp).testTag("viewer.parts"))
        if (three) mesh?.detail?.takeIf { it.isNotEmpty() }?.let { DMono(Tr.t(it), dcs.onSurfaceVariant, 11, Modifier.align(Alignment.BottomStart).padding(8.dp).background(dcs.surfaceVariant.copy(alpha = 0.85f)).padding(horizontal = 8.dp, vertical = 4.dp).testTag("viewer.detail")) }
        val l = layers
        if (!three && layersPresent.isNotEmpty() && l != null) {
            Row(Modifier.align(Alignment.TopStart).padding(8.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                ViewChip(Tr.t(l.head), l.mode > 0, "viewer.layers") { refs = null; menu = !menu }
                if (kind != "gerbers") {
                    if (comparing.isEmpty()) ViewChip(Msg.viewer_history_compare, refs != null, "viewer.compare") { menu = false; if (refs != null) refs = null else scope.launch { refs = runCatching { DataClient.refs(thread.id) }.getOrDefault(emptyList()) } }
                    else ViewChip(Msg.android_compare_close, true, "viewer.compare.close") { comparing = ""; scope.launch { runCatching { DataClient.watch(thread.id, kind, path, tree = tree, root = root) }.onFailure { error = it.message ?: "" } } }
                }
            }
            if (menu) LayerMenu(l, layersPresent, act, Modifier.align(Alignment.TopStart).padding(top = 44.dp, start = 8.dp))
            refs?.let { rows -> RefMenu(rows, { c -> refs = null; scope.launch { runCatching { DataClient.compare(thread.id, kind, c, l.bits, path); comparing = c }.onFailure { error = it.message ?: "" } } }, Modifier.align(Alignment.TopStart).padding(top = 44.dp, start = 8.dp)) }
        }
        val typing = (hand.draft?.writing ?: -1) >= 0
        boxed?.takeIf { !typing }?.let { b -> BoxedCard(b, thread.id, Modifier.align(Alignment.BottomCenter)) { boxed = null; lit = emptyList(); hand.marquee = null } }
        if (info.isNotEmpty() && !typing) {
            val openTarget = if (kind == "schematic") Probe.sheetTarget(info, sheets, currentFile, sheetInstance, root, sheetNameHint) else null
            ProbeCard(
                info = info,
                lit = lit.size,
                modifier = Modifier.align(Alignment.BottomCenter),
                onOpenSheet = openTarget?.let { (id, name) -> { info = ""; picked = ""; lit = emptyList(); onSheetNow(id, name) } },
            ) { info = ""; picked = ""; lit = emptyList() }
        }
        if (three && mesh?.mesh != null && !mesh.decoding) {
            Solid3dHudOverlay(
                orbitProvider = { orbitHolder.value },
                activePreset = activePreset,
                orthographic = orthographic,
                shadingMode = shadingMode,
                bodies = mesh.mesh.bodies,
                hiddenBodies = hiddenBodies,
                hudCollapsed = hudCollapsed,
                showPresets = info.isEmpty(),
                topClearance = if (say.isNotEmpty()) 44.dp else 0.dp,
                bottomStartClearance = if (progress.isNotEmpty()) 36.dp else 0.dp,
                onPreset = { preset -> surfaceRef?.applyPreset(preset, animated = true) },
                onFit = { surfaceRef?.fitAnimated(animated = true) },
                onToggleProjection = { orthographic = !orthographic },
                onShadingMode = { shadingMode = it },
                onToggleBody = { id -> hiddenBodies = if (id in hiddenBodies) hiddenBodies - id else hiddenBodies + id },
                onShowAllBodies = { hiddenBodies = emptySet() },
                onToggleHud = { hudCollapsed = !hudCollapsed },
            )
        }
    }
}

@Composable
private fun ViewChip(label: String, on: Boolean, tag: String, onClick: () -> Unit) {
    DText(label, if (on) dcs.primary else dcs.onSurface, 12, Modifier.clip(dShape).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, if (on) dcs.primary else dcs.outlineVariant), dShape).clickable(onClick = onClick).padding(horizontal = 10.dp, vertical = 6.dp).testTag(tag), bold = true, lines = 1)
}

/** KiCad's high contrast, as the hub lists it: how the others show (a board), a box per layer (show or hide it), its name (make it the active one, again: all back), a comparison's marks last, Reset layers. */
@Composable
private fun LayerMenu(l: DataClient.Layers, present: List<Int>, act: (String, String) -> Unit, modifier: Modifier) {
    Column(modifier.heightIn(max = 420.dp).clip(dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).verticalScroll(rememberScrollState()).background(dcs.surfaceVariant).padding(8.dp).testTag("layer.menu"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (l.modes) Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            listOf(Msg.viewer_layers_all, Msg.viewer_layers_dim, Msg.viewer_layers_only).forEachIndexed { i, label ->
                DText(label, if (l.mode == i) dcs.primary else dcs.onSurface, 12, Modifier.clip(dShape).border(BorderStroke(1.dp, if (l.mode == i) dcs.primary else dcs.outlineVariant), dShape).clickable { act("mode", i.toString()) }.padding(horizontal = 8.dp, vertical = 3.dp).testTag("layer.mode.$i"), bold = true, lines = 1)
            }
        }
        l.rows.filter { it.layer in present }.forEach { r ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(14.dp).border(BorderStroke(1.dp, dcs.outlineVariant)).background(if (r.on) dcs.primary else dcs.surfaceVariant).clickable { act("toggle", r.layer.toString()) }.testTag("layer.box.${r.layer}"))
                Spacer(Modifier.width(10.dp))
                DMono(Tr.t(r.name), if (r.active) dcs.primary else dcs.onSurface, 12, Modifier.clickable { act("pick", r.layer.toString()) }.testTag("layer.name.${r.layer}"))
            }
        }
        if (l.reset) DText(Msg.viewer_layers_reset, dcs.primary, 12, Modifier.clickable { act("reset", "") }.testTag("layer.reset"), bold = true, lines = 1)
    }
}

/** The versions a comparison may take, as the hub lists them; a press shows the Diff against that one. */
@Composable
private fun RefMenu(rows: List<DataClient.Ref>, pick: (String) -> Unit, modifier: Modifier) {
    Column(modifier.heightIn(max = 420.dp).clip(dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).verticalScroll(rememberScrollState()).background(dcs.surfaceVariant).padding(8.dp).testTag("compare.menu"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (rows.isEmpty()) DMono(Msg.android_compare_none, dcs.onSurfaceVariant, 12)
        rows.forEachIndexed { i, r ->
            Row(Modifier.clickable { pick(r.commit) }.testTag("compare.row.$i"), horizontalArrangement = Arrangement.spacedBy(8.dp)) { DMono(Tr.t(r.kind), dcs.onSurfaceVariant, 12); DMono(Tr.t(r.label), dcs.onSurface, 12) }
        }
    }
}

// ---- Mech: the project's models, one at a time
@Composable
private fun MechTab(thread: DThread, open: String?) {
    val scope = rememberCoroutineScope()
    val dark = appDark()
    var mech by remember { mutableStateOf<DataClient.Mech?>(null) }
    var part by remember(open) { mutableStateOf(open) }
    var scStatus by remember { mutableStateOf<DataClient.SolidCraftWebStatus?>(null) }
    var showWeb by remember { mutableStateOf(false) }
    var installing by remember { mutableStateOf(false) }
    var errMsg by remember { mutableStateOf("") }
    LaunchedEffect(thread.id) {
        mech = runCatching { DataClient.mech(thread.id) }.getOrNull()
        scStatus = runCatching { DataClient.solidCraftWebStatus() }.getOrNull()
    }
    LaunchedEffect(scStatus?.installing, installing) {
        if (scStatus?.installing == true || installing) {
            while (true) {
                delay(1200)
                val st = runCatching { DataClient.solidCraftWebStatus() }.getOrNull()
                if (st != null) {
                    scStatus = st
                    if (st.installed) {
                        installing = false
                        showWeb = true
                        break
                    }
                    if (!st.installing) {
                        installing = false
                        if (st.state == "failed" && st.note.isNotEmpty()) errMsg = st.note
                        break
                    }
                }
            }
        }
    }
    val m = mech
    // a file asked for that the project's list does not name (a multi-board assembly) comes first in it
    val parts = m?.let { if (open.isNullOrEmpty() || open in it.parts) it.parts else listOf(open) + it.parts }
    Column(Modifier.fillMaxSize()) {
        when {
            parts == null -> CircularProgressIndicator(Modifier.padding(24.dp))
            parts.isEmpty() -> DMono(Msg.android_mech_none, dcs.onSurfaceVariant, 12, Modifier.padding(24.dp))
            else -> {
                Row(
                    Modifier.fillMaxWidth().background(dcs.surfaceVariant).horizontalScroll(rememberScrollState()).padding(8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    parts.forEach { p ->
                        DMono(
                            p.substringAfterLast('/'),
                            if (p == part) dcs.onPrimary else dcs.onSurface,
                            12,
                            Modifier
                                .clip(dShape)
                                .background(if (p == part) dcs.primary else dcs.surfaceContainerHigh)
                                .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
                                .clickable { part = p }
                                .padding(horizontal = 10.dp, vertical = 6.dp)
                                .testTag("mech.part.${p.substringAfterLast('/')}"),
                        )
                    }
                    part?.takeIf { ext(it) in cadExt }?.let {
                        val installed = scStatus?.installed == true
                        val busy = installing || (scStatus?.installing == true)
                        DBtn(
                            when {
                                busy -> Msg.solidcraft_web_installing(scStatus?.note?.ifEmpty { "…" } ?: "…")
                                installed -> Msg.solidcraft_web_open
                                else -> Msg.solidcraft_web_install_btn
                            },
                            installed,
                            enabled = !busy,
                            modifier = Modifier.testTag("mech.solidcraft.web"),
                        ) {
                            errMsg = ""
                            if (installed) {
                                showWeb = true
                            } else {
                                installing = true
                                scope.launch {
                                    val r = runCatching { DataClient.solidCraftWebInstall() }
                                    installing = false
                                    if (r.isSuccess) {
                                        scStatus = r.getOrNull()
                                        if (scStatus?.installed == true) showWeb = true
                                    } else {
                                        errMsg = r.exceptionOrNull()?.message ?: Msg.android_file_bad
                                    }
                                }
                            }
                        }
                    }
                }
                if (errMsg.isNotEmpty()) {
                    DMono(errMsg, dcs.error, 11, Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 4.dp))
                }
                if (part == null) LaunchedEffect(m) { part = parts.first() }
                part?.let { MechSolid(thread, it) }
            }
        }
    }
    val launch = part?.takeIf { showWeb && ext(it) in cadExt }?.let { DataClient.solidCraftWebLaunch(thread.id, it, !dark) }
    if (launch != null) {
        SolidCraftWebModal(
            title = part?.substringAfterLast('/') ?: "",
            launch = launch,
            onClose = { showWeb = false },
        )
    }
}

private class SolidCraftBridge(
    private val onBootFailure: () -> Unit,
    private val onReady: () -> Unit,
    private val onSaving: () -> Unit,
    private val onSaved: (String) -> Unit,
    private val onError: (String) -> Unit,
) {
    @android.webkit.JavascriptInterface
    fun postMessage(raw: String) {
        val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return
        when (obj.optString("type")) {
            "bp:solidcraft:ready" -> onReady()
            "bp:solidcraft:saving" -> onSaving()
            "bp:solidcraft:saved" -> onSaved(obj.optString("path"))
            "bp:solidcraft:error" -> {
                if (obj.optString("op") == "boot") onBootFailure()
                onError(obj.optString("error"))
            }
        }
    }
}

@Composable
private fun SolidCraftWebModal(title: String, launch: Triple<String, String, String>, onClose: () -> Unit) {
    val mainHandler = remember { android.os.Handler(android.os.Looper.getMainLooper()) }
    val (url, expectedOrigin, token) = launch
    var loading by remember(url) { mutableStateOf(true) }
    var saving by remember(url) { mutableStateOf(false) }
    var statusText by remember(url) { mutableStateOf("") }
    var statusIsError by remember(url) { mutableStateOf(false) }
    var webViewRef by remember { mutableStateOf<android.webkit.WebView?>(null) }

    DisposableEffect(expectedOrigin) {
        onDispose {
            runCatching {
                val cm = android.webkit.CookieManager.getInstance()
                val secure = if (url.startsWith("https://")) "; Secure" else ""
                cm.setCookie(expectedOrigin, "bp_token=; Path=/; Max-Age=0; HttpOnly$secure")
                cm.flush()
            }
            webViewRef?.destroy()
            webViewRef = null
        }
    }

    androidx.compose.ui.window.Dialog(
        onDismissRequest = onClose,
        properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false),
    ) {
        androidx.activity.compose.BackHandler(onBack = onClose)
        Column(Modifier.fillMaxSize().background(dcs.background)) {
            Row(
                Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                DBtn("‹ " + Msg.common_close, false, modifier = Modifier.testTag("solidcraft.web.close"), onClick = onClose)
                DMono(title, dcs.onSurface, 13, Modifier.weight(1f), bold = true)
                if (statusText.isNotEmpty()) {
                    DMono(statusText, if (statusIsError) dcs.error else dcs.primary, 11)
                }
                DBtn(
                    if (saving) Msg.solidcraft_web_saving else Msg.solidcraft_web_save,
                    true,
                    enabled = !loading && !saving && ext(title) !in importOnlyStepExt,
                    modifier = Modifier.testTag("solidcraft.web.save"),
                ) {
                    saving = true
                    statusText = ""
                    statusIsError = false
                    webViewRef?.evaluateJavascript("window.__bpSolidCraft && window.__bpSolidCraft.save()", null)
                }
            }
            DLine()
            Box(Modifier.fillMaxSize().background(dcs.background)) {
                AndroidView(
                    modifier = Modifier.fillMaxSize().testTag("solidcraft.web.view"),
                    factory = { ctx ->
                        if (token.isNotEmpty()) {
                            val cm = android.webkit.CookieManager.getInstance()
                            cm.setAcceptCookie(true)
                            val secure = if (url.startsWith("https://")) "; Secure" else ""
                            cm.setCookie(expectedOrigin, "bp_token=$token; Path=/; HttpOnly$secure")
                            cm.flush()
                        }
                        android.webkit.WebView(ctx).apply {
                            settings.javaScriptEnabled = true
                            settings.domStorageEnabled = true
                            settings.useWideViewPort = true
                            settings.loadWithOverviewMode = true
                            settings.allowFileAccess = false
                            settings.allowContentAccess = false
                            val served = java.util.concurrent.atomic.AtomicReference<SolidEngine.Engine>()
                            addJavascriptInterface(
                                SolidCraftBridge(
                                    onBootFailure = { served.getAndSet(null)?.bootFailed() },
                                    onReady = { mainHandler.post { loading = false } },
                                    onSaving = { mainHandler.post { saving = true; statusIsError = false } },
                                    onSaved = { p ->
                                        mainHandler.post {
                                            saving = false
                                            statusIsError = false
                                            statusText = Msg.solidcraft_web_saved(p.substringAfterLast('/').ifEmpty { title })
                                        }
                                    },
                                    onError = { err ->
                                        mainHandler.post {
                                            loading = false
                                            saving = false
                                            statusIsError = true
                                            statusText = err.ifEmpty { Msg.android_file_bad }
                                        }
                                    },
                                ),
                                "BackplaneBridge",
                            )
                            webViewClient = object : android.webkit.WebViewClient() {
                                override fun shouldInterceptRequest(
                                    view: android.webkit.WebView?, request: android.webkit.WebResourceRequest?,
                                ): android.webkit.WebResourceResponse? {
                                    if (request == null || request.method != "GET" || request.isForMainFrame ||
                                        request.requestHeaders.keys.any { it.equals("Range", ignoreCase = true) }) return null
                                    val engine = SolidEngine.open(ctx.cacheDir, expectedOrigin, request.url.toString(), token)
                                        ?: return null
                                    served.set(engine)
                                    val headers = mapOf("X-Uncompressed-Length" to engine.length.toString(), "Content-Length" to engine.length.toString())
                                    return android.webkit.WebResourceResponse("application/wasm", null, 200, "OK", headers, engine.stream)
                                }

                                override fun shouldOverrideUrlLoading(view: android.webkit.WebView?, request: android.webkit.WebResourceRequest?): Boolean {
                                    val u = request?.url ?: return true
                                    val o = "${u.scheme}://${u.authority}"
                                    return o != expectedOrigin
                                }

                                override fun onReceivedError(
                                    view: android.webkit.WebView?,
                                    request: android.webkit.WebResourceRequest?,
                                    error: android.webkit.WebResourceError?,
                                ) {
                                    if (request?.isForMainFrame == true) {
                                        val msg = error?.description?.toString().orEmpty()
                                        mainHandler.post {
                                            loading = false
                                            saving = false
                                            statusIsError = true
                                            statusText = msg.ifEmpty { Msg.android_file_bad }
                                        }
                                    }
                                }

                                override fun onReceivedHttpError(
                                    view: android.webkit.WebView?,
                                    request: android.webkit.WebResourceRequest?,
                                    errorResponse: android.webkit.WebResourceResponse?,
                                ) {
                                    if (request?.isForMainFrame == true) {
                                        val code = errorResponse?.statusCode ?: 0
                                        mainHandler.post {
                                            loading = false
                                            saving = false
                                            statusIsError = true
                                            statusText = "HTTP $code"
                                        }
                                    }
                                }
                            }
                            webViewRef = this
                            if (token.isNotEmpty()) {
                                loadUrl(url, mapOf("Authorization" to "Bearer $token"))
                            } else {
                                loadUrl(url)
                            }
                        }
                    },
                )
                if (loading) {
                    Column(
                        Modifier.align(Alignment.Center).background(dcs.surfaceVariant.copy(alpha = .92f), dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(20.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        CircularProgressIndicator()
                        DMono(Msg.solidcraft_web_loading, dcs.onSurfaceVariant, 12)
                    }
                }
            }
        }
    }
}
@Composable
private fun MechSolid(thread: DThread, path: String) {
    var error by remember { mutableStateOf("") }
    LaunchedEffect(thread.id, path, DataClient.conn == DataClient.Conn.ONLINE) { error = ""; runCatching { DataClient.watch(thread.id, "3d", path) }.onFailure { error = it.message ?: "" } }
    val mesh = DataClient.plots.mesh?.takeIf { it.key.endsWith("/" + path) }   // the part asked for, not the board's model of the 3D tab
    val bgArgb = dcs.background.toArgb()
    val vbg = viewerBackdrop()   // the 3D background: the setting, or the theme's (redraws when either changes)
    var surfaceRef by remember(thread.id, path) { mutableStateOf<PlotSurface?>(null) }
    val orbitHolder = remember(thread.id, path) { mutableStateOf(Orbit().preset(ViewPreset.ISO)) }
    var activePreset by remember(thread.id, path) { mutableStateOf<ViewPreset?>(ViewPreset.ISO) }
    var orthographic by remember(thread.id, path) { mutableStateOf(false) }
    var shadingMode by remember(thread.id, path) { mutableStateOf(ShadingMode.SHADED) }
    var hiddenBodies by remember(thread.id, path) { mutableStateOf(emptySet<Int>()) }
    var hudCollapsed by remember(thread.id, path) { mutableStateOf(false) }
    val mechBg = dcs.background.toArgb() and 0xFFFFFF
    val markKey = if (canMark(thread)) mesh?.takeIf { it.mesh?.rough == false }?.key.orEmpty() else "" // (marks and boxes wait for the model itself)
    val hand = rememberHand(thread.id, markKey, path); val scope = rememberCoroutineScope()
    var boxed by remember(thread.id, path) { mutableStateOf<Boxed?>(null) }
    hand.surface = surfaceRef
    hand.boxes = markKey.isNotEmpty() && DataClient.has("boxSelect")
    hand.covered = boxed != null
    hand.onBox = { r -> scope.launch { boxed = boxModel(hand, r, markKey, path) } }
    LaunchedEffect(hand.mode) { if (hand.mode != ViewerMode.SELECT) { boxed = null; hand.marquee = null } }
    ViewerFrame(hand, ViewerMode.main(hand.boxes, markKey.isNotEmpty()), true, { d -> sendMarkedPicture(hand, d, thread.id, "model", path) }, Modifier.background(dcs.background)) {
        AndroidView(factory = { PlotSurface(it).also { s -> s.defaultBg(mechBg); surfaceRef = s } }, modifier = Modifier.fillMaxSize().testTag("mech.surface"), onRelease = { it.releaseGl(); if (surfaceRef === it) surfaceRef = null }, update = { s ->
            surfaceRef = s
            s.defaultBg(mechBg); s.hand = hand
            s.bindSource(thread.id + "\u0000mech\u0000" + path); s.setThree(true)
            s.backdrop(vbg)
            s.onFiner = { key, a -> DataClient.scope.launch { runCatching { DataClient.call("viewer.refine", JSONObject().put("key", key).put("at", JSONArray(a.take(3).map { it.toDouble() })).put("r", a[3].toDouble())) } } }
            s.onOrbitBasisChanged = { o -> orbitHolder.value = o }
            s.onPresetChanged = { p -> activePreset = p }
            s.onError = { msg -> error = msg }
            s.setOrthographic(orthographic)
            s.setShadingMode(shadingMode)
            s.setHiddenBodies(hiddenBodies)
            val c = bgArgb; s.renderer.bg = floatArrayOf(((c shr 16) and 255) / 255f, ((c shr 8) and 255) / 255f, (c and 255) / 255f)
            s.mesh(mesh)
        })
        val say = if (error.isNotEmpty()) error else mesh?.takeIf { !it.decoding && !it.rough }?.none.orEmpty()
        if (say.isNotEmpty()) DMono(Tr.t(say), dcs.onSurfaceVariant, 12, Modifier.align(Alignment.Center).padding(24.dp))
        else if (mesh?.mesh == null || mesh.decoding) Loading(Msg.android_viewer_loading3d, Modifier.align(Alignment.Center))
        else {
            Solid3dHudOverlay(
                orbitProvider = { orbitHolder.value },
                activePreset = activePreset,
                orthographic = orthographic,
                shadingMode = shadingMode,
                bodies = mesh.mesh.bodies,
                hiddenBodies = hiddenBodies,
                hudCollapsed = hudCollapsed,
                onPreset = { preset -> surfaceRef?.applyPreset(preset, animated = true) },
                onFit = { surfaceRef?.fitAnimated(animated = true) },
                onToggleProjection = { orthographic = !orthographic },
                onShadingMode = { shadingMode = it },
                onToggleBody = { id -> hiddenBodies = if (id in hiddenBodies) hiddenBodies - id else hiddenBodies + id },
                onShowAllBodies = { hiddenBodies = emptySet() },
                onToggleHud = { hudCollapsed = !hudCollapsed },
            )
        }
        // a rough first picture of a STEP: its detail still loads, or why none comes
        mesh?.detail?.takeIf { it.isNotEmpty() }?.let { DMono(Tr.t(it), dcs.onSurfaceVariant, 11, Modifier.align(Alignment.BottomStart).padding(8.dp).background(dcs.surfaceVariant.copy(alpha = 0.85f)).padding(horizontal = 8.dp, vertical = 4.dp).testTag("viewer.detail")) }
        boxed?.let { b -> BoxedCard(b, thread.id, Modifier.align(Alignment.BottomCenter).padding(bottom = 58.dp)) { boxed = null; hand.marquee = null } } // (over the row of views)
    }
}

private fun presetShortLabel(p: ViewPreset): String = when (p) {
    ViewPreset.ISO -> Msg.viewer_c_view_iso
    ViewPreset.TOP -> Msg.viewer_c_view_top
    ViewPreset.BOTTOM -> Msg.viewer_c_view_btm
    ViewPreset.FRONT -> Msg.viewer_c_view_front
    ViewPreset.BACK -> Msg.viewer_c_view_back
    ViewPreset.RIGHT -> Msg.viewer_c_view_right
    ViewPreset.LEFT -> Msg.viewer_c_view_left
}

private fun presetFullName(p: ViewPreset): String = when (p) {
    ViewPreset.ISO -> Msg.viewer_c_view_iso
    ViewPreset.TOP -> Msg.viewer_c_view_top
    ViewPreset.BOTTOM -> Msg.viewer_c_view_bottom
    ViewPreset.FRONT -> Msg.viewer_c_view_front
    ViewPreset.BACK -> Msg.viewer_c_view_back
    ViewPreset.RIGHT -> Msg.viewer_c_view_right
    ViewPreset.LEFT -> Msg.viewer_c_view_left
}

private fun shadingLabel(m: ShadingMode): String = when (m) {
    ShadingMode.SHADED -> Msg.viewer_c_shade_shaded
    ShadingMode.EDGES -> Msg.viewer_c_shade_edges
    ShadingMode.XRAY -> Msg.viewer_c_shade_xray
    ShadingMode.WIRE -> Msg.viewer_c_shade_wire
}

@Composable
private fun BoxScope.Solid3dHudOverlay(
    orbitProvider: () -> Orbit,
    activePreset: ViewPreset?,
    orthographic: Boolean,
    shadingMode: ShadingMode,
    bodies: List<MeshBody>,
    hiddenBodies: Set<Int>,
    hudCollapsed: Boolean,
    showPresets: Boolean = true,
    topClearance: androidx.compose.ui.unit.Dp = 0.dp,
    bottomStartClearance: androidx.compose.ui.unit.Dp = 0.dp,
    onPreset: (ViewPreset) -> Unit,
    onFit: () -> Unit,
    onToggleProjection: () -> Unit,
    onShadingMode: (ShadingMode) -> Unit,
    onToggleBody: (Int) -> Unit,
    onShowAllBodies: () -> Unit,
    onToggleHud: () -> Unit,
) {
    var shadeMenuOpen by remember { mutableStateOf(false) }
    var bodiesOpen by remember { mutableStateOf(false) }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val landscape = maxWidth > maxHeight

        if (hudCollapsed) {
            val showDesc = Msg.viewer_c_hud_show_desc
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .navigationBarsPadding()
                    .displayCutoutPadding()
                    .padding(10.dp)
                    .heightIn(min = 48.dp)
                    .clip(dShapeCard)
                    .background(dcs.surfaceVariant.copy(alpha = 0.88f))
                    .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                    .semantics { contentDescription = showDesc }
                    .clickable(onClick = onToggleHud)
                    .padding(horizontal = 14.dp, vertical = 10.dp)
                    .testTag("cad.hud.show"),
                contentAlignment = Alignment.Center,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Icon(Icons.Filled.Visibility, contentDescription = null, tint = dcs.primary, modifier = Modifier.size(18.dp))
                    DMono(Msg.viewer_c_hud_show, dcs.onSurface, 12, bold = true)
                }
            }
            return@BoxWithConstraints
        }

        // Top-start display & inspection bar (Persp/Ortho, Shading mode, Bodies drawer, Hide HUD)
        Column(
            Modifier
                .align(Alignment.TopStart)
                .displayCutoutPadding()
                .padding(start = 10.dp, top = 10.dp + topClearance, end = 74.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                Modifier
                    .clip(dShapeCard)
                    .background(dcs.surfaceVariant.copy(alpha = 0.88f))
                    .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 4.dp, vertical = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val projText = if (orthographic) Msg.viewer_c_proj_ortho else Msg.viewer_c_proj_persp
                val projHint = Msg.viewer_c_proj_hint(projText)
                HudChip(
                    label = projText,
                    active = orthographic,
                    tag = "cad.proj",
                    desc = projHint,
                    onClick = { shadeMenuOpen = false; bodiesOpen = false; onToggleProjection() },
                )
                HudChip(
                    label = shadingLabel(shadingMode),
                    active = shadeMenuOpen || shadingMode != ShadingMode.SHADED,
                    tag = "cad.shade",
                    desc = shadingLabel(shadingMode),
                    onClick = { bodiesOpen = false; shadeMenuOpen = !shadeMenuOpen },
                )
                if (bodies.size > 1) {
                    val visibleCount = bodies.count { it.id !in hiddenBodies }
                    val bodiesLabel = if (hiddenBodies.isEmpty()) Msg.viewer_c_bodies_count(bodies.size.toString()) else "${Msg.viewer_c_bodies} $visibleCount/${bodies.size}"
                    HudChip(
                        label = bodiesLabel,
                        active = bodiesOpen || hiddenBodies.isNotEmpty(),
                        tag = "cad.bodies",
                        desc = bodiesLabel,
                        onClick = { shadeMenuOpen = false; bodiesOpen = !bodiesOpen },
                    )
                }
                val hideDesc = Msg.viewer_c_hud_hide_desc
                Box(
                    Modifier
                        .heightIn(min = 48.dp)
                        .widthIn(min = 48.dp)
                        .clip(dShape)
                        .semantics { contentDescription = hideDesc }
                        .clickable { shadeMenuOpen = false; bodiesOpen = false; onToggleHud() }
                        .padding(horizontal = 10.dp, vertical = 8.dp)
                        .testTag("cad.hud.hide"),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Filled.VisibilityOff, contentDescription = null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp))
                }
            }

            if (shadeMenuOpen) {
                Row(
                    Modifier
                        .clip(dShapeCard)
                        .background(dcs.surfaceVariant.copy(alpha = 0.94f))
                        .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                        .horizontalScroll(rememberScrollState())
                        .padding(4.dp)
                        .testTag("cad.shade.menu"),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    ShadingMode.entries.forEach { m ->
                        val lbl = shadingLabel(m)
                        HudChip(
                            label = lbl,
                            active = shadingMode == m,
                            tag = "cad.shade.${m.name.lowercase()}",
                            desc = lbl,
                            onClick = { onShadingMode(m); shadeMenuOpen = false },
                        )
                    }
                }
            }

            if (bodiesOpen && bodies.size > 1) {
                BodiesDrawer(
                    bodies = bodies,
                    hiddenBodies = hiddenBodies,
                    onToggleBody = onToggleBody,
                    onShowAll = onShowAllBodies,
                )
            }
        }

        // Top-end live 3D XYZ orientation triad (tap resets to Iso; reads orbit only in draw phase)
        OrientationTriad(
            orbitProvider = orbitProvider,
            modifier = Modifier
                .align(Alignment.TopEnd)
                .displayCutoutPadding()
                .padding(top = 10.dp + topClearance, end = 10.dp),
            onTap = onFit,
        )

        // Thumb-reachable view preset bar: BottomCenter in Portrait, BottomEnd in Landscape (keeps center model unobstructed)
        if (showPresets) {
            val topShown = if (activePreset == ViewPreset.BOTTOM) ViewPreset.BOTTOM else ViewPreset.TOP
            val frontShown = if (activePreset == ViewPreset.BACK) ViewPreset.BACK else ViewPreset.FRONT
            val rightShown = if (activePreset == ViewPreset.LEFT) ViewPreset.LEFT else ViewPreset.RIGHT

            Row(
                Modifier
                    .align(if (landscape) Alignment.BottomEnd else Alignment.BottomCenter)
                    .navigationBarsPadding()
                    .displayCutoutPadding()
                    .padding(start = 10.dp, end = 10.dp, bottom = 10.dp + bottomStartClearance)
                    .clip(dShapeCard)
                    .background(dcs.surfaceVariant.copy(alpha = 0.90f))
                    .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 4.dp, vertical = 2.dp)
                    .testTag("cad.presets"),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PresetChip(
                    preset = ViewPreset.ISO,
                    active = activePreset == ViewPreset.ISO,
                    tag = "cad.preset.iso",
                    onClick = { onPreset(ViewPreset.ISO) },
                )
                PresetChip(
                    preset = topShown,
                    active = activePreset == ViewPreset.TOP || activePreset == ViewPreset.BOTTOM,
                    tag = "cad.preset.top",
                    onClick = {
                        val next = if (activePreset == topShown) topShown.opposite() else ViewPreset.TOP
                        onPreset(next)
                    },
                )
                PresetChip(
                    preset = frontShown,
                    active = activePreset == ViewPreset.FRONT || activePreset == ViewPreset.BACK,
                    tag = "cad.preset.front",
                    onClick = {
                        val next = if (activePreset == frontShown) frontShown.opposite() else ViewPreset.FRONT
                        onPreset(next)
                    },
                )
                PresetChip(
                    preset = rightShown,
                    active = activePreset == ViewPreset.RIGHT || activePreset == ViewPreset.LEFT,
                    tag = "cad.preset.right",
                    onClick = {
                        val next = if (activePreset == rightShown) rightShown.opposite() else ViewPreset.RIGHT
                        onPreset(next)
                    },
                )
                Box(Modifier.padding(horizontal = 2.dp).width(1.dp).height(24.dp).background(dcs.outlineVariant))
                HudChip(
                    label = Msg.viewer_fit,
                    active = false,
                    tag = "cad.preset.fit",
                    desc = Msg.viewer_fit,
                    onClick = onFit,
                )
            }
        }
    }
}

@Composable
private fun HudChip(label: String, active: Boolean, tag: String, desc: String, onClick: () -> Unit) {
    Box(
        Modifier
            .heightIn(min = 48.dp)
            .widthIn(min = 48.dp)
            .clip(dShape)
            .background(if (active) dcs.primary.copy(alpha = 0.16f) else Color.Transparent)
            .border(
                BorderStroke(1.dp, if (active) dcs.primary else Color.Transparent),
                dShape,
            )
            .semantics {
                selected = active
                contentDescription = desc
            }
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 8.dp)
            .testTag(tag),
        contentAlignment = Alignment.Center,
    ) {
        DMono(label, if (active) dcs.primary else dcs.onSurface, 12, bold = active, lines = 1)
    }
}

@Composable
private fun PresetChip(preset: ViewPreset, active: Boolean, tag: String, onClick: () -> Unit) {
    val label = presetShortLabel(preset)
    val fullName = presetFullName(preset)
    val a11y = if (active && preset.isAxisPair()) {
        Msg.viewer_c_view_flip_hint(fullName, presetFullName(preset.opposite()))
    } else {
        Msg.viewer_c_view_select_hint(fullName)
    }
    Box(
        Modifier
            .heightIn(min = 48.dp)
            .widthIn(min = 48.dp)
            .clip(dShape)
            .background(if (active) dcs.primary else Color.Transparent)
            .semantics {
                selected = active
                contentDescription = a11y
                stateDescription = fullName
            }
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 8.dp)
            .testTag(tag),
        contentAlignment = Alignment.Center,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
            DMono(label, if (active) dcs.onPrimary else dcs.onSurface, 12, bold = active, lines = 1)
            if (active && preset.isAxisPair()) {
                DMono("⇄", dcs.onPrimary.copy(alpha = 0.85f), 11, bold = true, lines = 1)
            }
        }
    }
}

@Composable
private fun BodiesDrawer(
    bodies: List<MeshBody>,
    hiddenBodies: Set<Int>,
    onToggleBody: (Int) -> Unit,
    onShowAll: () -> Unit,
) {
    Column(
        Modifier
            .widthIn(min = 200.dp, max = 260.dp)
            .heightIn(max = 310.dp)
            .clip(dShapeCard)
            .background(dcs.surfaceVariant.copy(alpha = 0.94f))
            .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
            .padding(8.dp)
            .testTag("cad.bodies.drawer"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            DMono(Msg.viewer_c_bodies_count(bodies.size.toString()), dcs.onSurfaceVariant, 11, bold = true)
            if (hiddenBodies.isNotEmpty()) {
                Box(
                    Modifier
                        .heightIn(min = 48.dp)
                        .widthIn(min = 48.dp)
                        .clip(dShape)
                        .clickable(onClick = onShowAll)
                        .padding(horizontal = 10.dp, vertical = 8.dp)
                        .testTag("cad.bodies.showall"),
                    contentAlignment = Alignment.Center,
                ) {
                    DMono(Msg.gpui_show_all, dcs.primary, 11, bold = true)
                }
            }
        }
        Column(
            Modifier.verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            bodies.forEachIndexed { idx, body ->
                val visible = body.id !in hiddenBodies
                val swatch = Color(0xFF000000L or (body.color.toLong() and 0xFFFFFFL))
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .clip(dShape)
                        .background(if (visible) Color.Transparent else dcs.surface.copy(alpha = 0.5f))
                        .clickable { onToggleBody(body.id) }
                        .padding(horizontal = 8.dp, vertical = 6.dp)
                        .testTag("cad.body.${body.id}"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(
                        Modifier
                            .size(14.dp)
                            .clip(CircleShape)
                            .background(if (visible) swatch else swatch.copy(alpha = 0.25f))
                            .border(BorderStroke(1.dp, dcs.outlineVariant), CircleShape),
                    )
                    Column(Modifier.weight(1f)) {
                        DMono(Msg.viewer_c_body_n((idx + 1).toString()), if (visible) dcs.onSurface else dcs.onSurfaceVariant, 12, bold = visible, lines = 1)
                        DMono(Msg.viewer_c_body_tris(body.triCount.toString()), dcs.onSurfaceVariant, 10, lines = 1)
                    }
                    Icon(
                        if (visible) Icons.Filled.Visibility else Icons.Filled.VisibilityOff,
                        contentDescription = null,
                        tint = if (visible) dcs.primary else dcs.onSurfaceVariant,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun OrientationTriad(orbitProvider: () -> Orbit, modifier: Modifier = Modifier, onTap: () -> Unit) {
    val desc = Msg.viewer_c_triad_desc
    Box(
        modifier
            .size(54.dp)
            .clip(CircleShape)
            .background(dcs.surfaceVariant.copy(alpha = 0.84f))
            .border(BorderStroke(1.dp, dcs.outlineVariant), CircleShape)
            .semantics { contentDescription = desc }
            .clickable(onClick = onTap)
            .testTag("cad.triad"),
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.fillMaxSize().padding(8.dp)) {
            val orbit = orbitProvider()
            val cx = size.width * 0.5f
            val cy = size.height * 0.5f
            val len = size.minDimension * 0.42f
            // Project world axes X=(1,0,0), Y=(0,1,0), Z=(0,0,1) onto camera (r, u, f)
            // Note: PlotMesh/world Y is flipped by scaleM(1,-1,1), so we project into camera basis directly.
            data class AxisDraw(val px: Float, val py: Float, val depth: Float, val color: Color)
            val axes = listOf(
                AxisDraw(orbit.r[0], -orbit.u[0], orbit.f[0], Color(0xFFE05252)),
                AxisDraw(orbit.r[1], -orbit.u[1], orbit.f[1], Color(0xFF46B868)),
                AxisDraw(orbit.r[2], -orbit.u[2], orbit.f[2], Color(0xFF4C9AFF)),
            ).sortedBy { it.depth }
            val origin = Offset(cx, cy)
            for (ax in axes) {
                val end = Offset(cx + ax.px * len, cy + ax.py * len)
                drawLine(ax.color, origin, end, strokeWidth = 2.5f * density, cap = StrokeCap.Round)
                drawCircle(ax.color, radius = 3.2f * density, center = end)
            }
            drawCircle(Color(0xFFCBD5E1), radius = 2.0f * density, center = origin)
        }
    }
}

/** A model on its way: a spinner and what it waits for, over the board's plain slab while the parts come (never a blank view) */
@Composable
private fun Loading(text: String, modifier: Modifier) {
    Column(modifier.background(dcs.surfaceVariant.copy(alpha = 0.85f)).padding(16.dp).testTag("viewer.loading"), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
        CircularProgressIndicator()
        DMono(text, dcs.onSurfaceVariant, 12)
    }
}

// ---- Files: browse the project, preview what a phone can show, open a board, schematic or model in its tab
private val imageExt = setOf("png", "jpg", "jpeg", "gif", "webp", "bmp")
private val textExt = setOf("txt", "md", "markdown", "csv", "json", "log", "yaml", "yml", "toml", "kicad_pro", "sh", "rs", "py", "js", "ts", "kt", "swift", "bend", "cfg", "ini")
private val importOnlyStepExt = setOf("stpx", "stpz", "stepz", "step.gz", "stp.gz")
private val cadExt = importOnlyStepExt + setOf("osd", "step", "stp", "glb", "sc", "solidcraft", "iges", "igs", "stl", "3mf", "obj")
private fun ext(name: String) = importOnlyStepExt.firstOrNull { name.endsWith(".$it", ignoreCase = true) }
    ?: name.substringAfterLast('.', "").lowercase()

@Composable
internal fun EditorMenu(tid: String, path: String, line: Int = 1, col: Int = 1, link: Boolean = false, compact: Boolean = false) {
    var expanded by remember(tid, path) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val shares = LocalShares.current
    val context = androidx.compose.ui.platform.LocalContext.current
    val window = androidx.compose.ui.platform.LocalWindowInfo.current
    val notices = LocalEditorNotices.current
    fun shareFile(copy: Boolean = false) {
        expanded = false
        scope.launch {
            val relative = if (!link) path else runCatching {
                DataClient.call("files.reveal", org.json.JSONObject().put("thread", tid)
                    .put("path", path).put("how", "editor-uri-link")).getString("relative")
            }.getOrNull()
            val bytes = relative?.let { DataClient.fileBytes(tid, it) }
            // The popup retains focus through its exit animation. Wait for dismissal
            // so a quick download still reaches the foreground-only share guard.
            val focused = kotlinx.coroutines.withTimeoutOrNull(1000) {
                snapshotFlow { window.isWindowFocused }.first { it }
            }
            if (bytes != null && relative != null && focused == true) {
                val name = relative.substringAfterLast('/')
                if (copy) {
                    val ok = runCatching { Downloads.copy(context, clipboardSnapshot(context, name, bytes)) }.isSuccess
                    DataClient.say(if (ok) Msg.android_copied else Msg.gpui_f_note_notcopied)
                } else shares.send(name, { !expanded }) { bytes.inputStream() }
            }
            else android.widget.Toast.makeText(context, Msg.android_file_bad, android.widget.Toast.LENGTH_LONG).show()
        }
    }
    fun launchEditor() {
        expanded = false
        scope.launch {
            val result = runCatching { DataClient.openEditor(tid, path, line, col, link) }
            notices.currentSnackbarData?.dismiss()
            val response = notices.showSnackbar(
                message = result.getOrElse { it.message ?: Msg.editor_failed },
                actionLabel = if (result.isFailure && path.isNotEmpty()) Msg.android_download_share else null,
                duration = SnackbarDuration.Short)
            if (response == SnackbarResult.ActionPerformed) shareFile()
        }
    }
    Box {
        val labelled = !compact && (link || path.isEmpty())
        val button = Modifier.clickable(onClickLabel = Msg.editor_open) {
            if (path.isEmpty()) launchEditor() else expanded = true
        }
        if (compact) {
            Text("↗", button.padding(horizontal = 2.dp), color = dcs.primary, fontSize = 14.sp, maxLines = 1)
        } else {
            Box(
                Modifier.padding(horizontal = 4.dp).defaultMinSize(minWidth = 48.dp, minHeight = 48.dp).then(button),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    if (labelled) Msg.editor_open + " ↗" else "↗",
                    Modifier.clip(dShape).background(dcs.surfaceVariant).padding(horizontal = 10.dp, vertical = 8.dp),
                    color = dcs.primary,
                    fontSize = if (labelled) 12.sp else 18.sp,
                    maxLines = 1,
                )
            }
        }
        androidx.compose.material3.DropdownMenu(expanded, { expanded = false }) {
            androidx.compose.material3.DropdownMenuItem(text = { Text(Msg.editor_desktop) }, onClick = { launchEditor() })
            if (!DataClient.streamer && path.isNotEmpty()) androidx.compose.material3.DropdownMenuItem(text = { Text(Msg.android_download_share + " · " + path.substringAfterLast('/').substringBeforeLast("#L").replace(Regex(""":\d+(?::\d+)?$"""), ""), maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis) }, onClick = {
                shareFile()
            })
            if (!DataClient.streamer && path.isNotEmpty()) androidx.compose.material3.DropdownMenuItem(text = { Text(Msg.common_copy) }, onClick = { shareFile(copy = true) })
        }
    }
}

@Composable
private fun FilesTab(
    thread: DThread,
    start: String,
    startLine: Int,
    refreshKey: String = "",
    onListingChanged: (String) -> Unit = {},
    open: (Target) -> Unit,
) {
    // a linked file: its folder behind it, the file open at the line
    var dir by remember { mutableStateOf(start.substringBeforeLast('/', "")) }
    var list by remember { mutableStateOf<List<DataClient.Entry>?>(null) }
    var err by remember { mutableStateOf("") }
    var preview by remember { mutableStateOf<String?>(start.ifEmpty { null }) }
    var previewLine by remember { mutableStateOf(startLine) }
    ShareOrigin { dir to preview }
    LaunchedEffect(thread.id, dir, refreshKey) {
        if (list == null) err = ""
        runCatching { DataClient.entries(thread.id, dir) }
            .onSuccess {
                list = it
                err = ""
                onListingChanged("$dir|" + it.joinToString(",") { e -> "${e.name}:${e.dir}:${e.size}" })
            }
            .onFailure { err = it.message ?: "" }
    }
    if (preview != null) { FilePreview(thread, preview!!, previewLine) { preview = null; previewLine = 0 }; return }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            if (dir.isNotEmpty()) DMono("..", dcs.primary, 13, Modifier.clickable { dir = dir.substringBeforeLast('/', "") }.padding(end = 12.dp).testTag("files.up"), bold = true)
            DMono("/" + dir, dcs.onSurface, 12)
        }
        DLine()
        if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 12, Modifier.padding(12.dp))
        val l = list
        if (l == null && err.isEmpty()) CircularProgressIndicator(Modifier.padding(24.dp))
        l?.let { es ->
            if (es.isEmpty()) DMono(Msg.android_folder_empty, dcs.onSurfaceVariant, 12, Modifier.padding(12.dp))
            LazyColumn(Modifier.fillMaxSize().testTag("files.list")) {
                items(es.sortedWith(compareBy({ !it.dir }, { it.name.lowercase() })), key = { it.name }) { e ->
                    val full = if (dir.isEmpty()) e.name else "$dir/${e.name}"
                    Column(Modifier.fillMaxWidth().clickable {
                        if (e.dir) dir = full else when (val x = ext(e.name)) {
                            "kicad_pcb", "pcbdoc" -> open(Target("Board", full)); "kicad_sch", "schdoc" -> open(Target("Schematic", full))
                            in cadExt -> open(Target("Mech", full))
                            else -> preview = full
                        }
                    }.testTag("file.${e.name}")) {
                        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                            androidx.compose.material3.Icon(if (e.dir) Icons.Default.Folder else Icons.Default.Description, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp)); Spacer(Modifier.width(10.dp))
                            Text(streamed(e.name), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp, maxLines = 1)
                            if (!e.dir) { DMono(size(e.size)); EditorMenu(thread.id, full) }
                        }
                        DLine()
                    }
                }
            }
        }
    }
}
/** A file with its line numbers, scrolled to the line a link named and that line marked. */
@Composable
private fun LinedText(text: String, line: Int) {
    val lines = remember(text) { text.split('\n') }
    val st = androidx.compose.foundation.lazy.rememberLazyListState()
    LaunchedEffect(line) { st.scrollToItem((line - 4).coerceIn(0, (lines.size - 1).coerceAtLeast(0))) }
    LazyColumn(Modifier.fillMaxSize().testTag("preview.text"), state = st) {
        items(lines.size) { i ->
            Row(Modifier.fillMaxWidth().background(if (i + 1 == line) dcs.primary.copy(alpha = .22f) else Color.Transparent).then(if (i + 1 == line) Modifier.testTag("preview.line") else Modifier).padding(vertical = 1.dp)) {
                Text(streamed("${i + 1}"), Modifier.width(44.dp).padding(end = 8.dp), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, textAlign = androidx.compose.ui.text.style.TextAlign.End)
                Text(streamed(lines[i].ifEmpty { " " }), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp)
            }
        }
    }
}
private fun size(n: Long) = when { n < 1024 -> "$n B"; n < 1 shl 20 -> "${n / 1024} KB"; else -> "${n shr 20} MB" }

internal class PreviewAction(val tag: String, val label: String, val onClick: (() -> Unit)?)

// Both slots exist from the first frame. A tap aimed at Download must never become Share.
internal fun previewActions(name: String, shares: ShareRequests, bytes: () -> ByteArray?, copy: (ByteArray) -> Unit, download: () -> Unit): List<PreviewAction> {
    val share = bytes()?.let { b ->
        { shares.send(name, { bytes() === b }) { b.inputStream() } }
    }
    return listOf(
        PreviewAction("preview.download", Msg.android_download_button, download),
        PreviewAction("preview.copy", Msg.common_copy, bytes()?.let { b -> { if (bytes() === b) copy(b) } }),
        PreviewAction("preview.share", Msg.android_files_share, share),
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PreviewHeader(name: String, close: () -> Unit, actions: List<PreviewAction>) {
    BoxWithConstraints(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 6.dp)) {
        // Leave room for Back even when the translated buttons need two rows.
        val actionWidth = (maxWidth - 64.dp).coerceAtLeast(0.dp)
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f).heightIn(min = 48.dp).clickable(onClickLabel = Msg.tour_back, role = Role.Button, onClick = close)
                .testTag("preview.back").padding(end = 6.dp), contentAlignment = Alignment.CenterStart) {
                DMono("‹ " + name, dcs.primary, 13, bold = true)
            }
            FlowRow(Modifier.widthIn(max = actionWidth), horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
                verticalArrangement = Arrangement.spacedBy(6.dp)) {
                for (action in actions) {
                    val enabled = action.onClick != null
                    // A press begun on disabled Share must not complete on the enabled button.
                    key(action.tag, enabled) {
                        DBtn(action.label, false, enabled = enabled, lines = 2,
                            modifier = Modifier.testTag(action.tag).semantics { role = Role.Button }.minimumInteractiveComponentSize()) {
                            action.onClick?.invoke()
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun FilePreview(thread: DThread, path: String, line: Int = 0, close: () -> Unit) {
    var bytes by remember(path) { mutableStateOf<ByteArray?>(null) }
    var failed by remember(path) { mutableStateOf(false) }
    LaunchedEffect(path) { bytes = DataClient.fileBytes(thread.id, path); failed = bytes == null }
    androidx.activity.compose.BackHandler(onBack = close)
    Column(Modifier.fillMaxSize()) {
        val name = path.substringAfterLast('/')
        val ctx = androidx.compose.ui.platform.LocalContext.current
        val scope = rememberCoroutineScope()
        val actions = previewActions(name, LocalShares.current, { bytes }, { data ->
            scope.launch {
                val ok = runCatching {
                    val f = clipboardSnapshot(ctx, name, data)
                    if (bytes !== data) return@launch
                    Downloads.copy(ctx, f)
                }.isSuccess
                DataClient.say(if (ok) Msg.android_copied else Msg.gpui_f_note_notcopied)
            }
        }) { Downloads.project(ctx, thread.id, path) }
        PreviewHeader(name, close, actions + PreviewAction("preview.editor", Msg.editor_desktop) {
            scope.launch {
                runCatching { DataClient.openEditor(thread.id, path, line, 1) }.onSuccess { DataClient.say(it) }.onFailure {
                    android.widget.Toast.makeText(ctx, it.message ?: Msg.editor_failed, android.widget.Toast.LENGTH_LONG).show()
                }
            }
        })
        DLine()
        val b = bytes
        val editable = b != null && (ext(path) in textExt || b.size < 200_000 && b.none { it.toInt() == 0 }) && line == 0
        if (editable) { QuickEdit(thread, path, b!!) { bytes = it }; return@Column }
        when {
            failed -> DMono(Msg.android_file_bad, dcs.error, 12, Modifier.padding(16.dp))
            b == null -> CircularProgressIndicator(Modifier.padding(24.dp))
            ext(path) in imageExt -> {
                ZoomPic(b, Modifier.fillMaxSize().padding(8.dp).testTag("preview.image"))
            }
            ext(path) == "pdf" -> PdfPreview(b)
            ext(path) in textExt || b.size < 200_000 && b.none { it.toInt() == 0 } -> {
                val text = remember(b) { String(b, Charsets.UTF_8).take(200_000) }
                if (line > 0) { LinedText(text, line); return@Column }
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(12.dp).testTag("preview.text")) {
                    if (ext(path) == "md" || ext(path) == "markdown") MdText(text, thread = thread.id, soft = true, basePath = path) else Text(streamed(text), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp)
                }
            }
            else -> DMono(Msg.android_file_nopreview(size(b.size.toLong())), dcs.onSurfaceVariant, 12, Modifier.padding(16.dp))
        }
    }
}

/** A text file read, or edited and saved: Edit turns the text into a field, the bar says Unsaved while it differs from what was loaded,
 *  Save writes it through the hub's guarded save (the SHA it was loaded at), and a file changed on disk since is never overwritten
 *  without asking (Reload, or Overwrite). A Markdown note reads rendered until Edit. */
@Composable
private fun QuickEdit(thread: DThread, path: String, b: ByteArray, saved: (ByteArray) -> Unit) {
    val scope = rememberCoroutineScope()
    var loaded by remember(path) { mutableStateOf<DataClient.Loaded?>(null) }
    var text by remember(path) { mutableStateOf(TextFieldValue(String(b, Charsets.UTF_8).take(200_000))) }
    var editing by remember(path) { mutableStateOf(false) }
    var note by remember(path) { mutableStateOf("") }
    var conflict by remember(path) { mutableStateOf<String?>(null) }
    var busy by remember(path) { mutableStateOf(false) }
    var loading by remember(path) { mutableStateOf(true) }
    suspend fun load() {
        loading = true
        val next = DataClient.fileLoad(thread.id, path)
        if (next == null || next.binary || next.truncated) {
            note = Msg.android_file_bad
        } else {
            loaded = next
            text = TextFieldValue(next.text)
            conflict = null
            note = ""
        }
        loading = false
    }
    LaunchedEffect(path) { load() }
    val base = loaded?.text ?: String(b, Charsets.UTF_8)
    val dirty = text.text != base
    val canSave = dirty && loaded != null && loaded?.truncated != true && !busy && !loading
    fun save(over: Boolean) {
        if (busy) return
        val l = loaded ?: return
        val sent = text.text
        val sha = if (over) conflict ?: return else l.sha
        busy = true
        scope.launch {
            when (val r = DataClient.fileSave(thread.id, path, sent, sha)) {
                is DataClient.Saved.Ok -> { loaded = l.copy(text = sent, sha = r.sha); conflict = null
                    note = if (text.text == sent) Msg.android_files_saved else ""
                    saved(sent.toByteArray()) }
                is DataClient.Saved.Conflict -> { conflict = r.sha; note = Msg.android_files_conflict }
                is DataClient.Saved.Failed -> note = r.why
            }
            busy = false
        }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            ViewChip(Msg.android_files_read, !editing, "edit.read") { editing = false }
            Spacer(Modifier.width(6.dp))
            ViewChip(Msg.android_files_edit, editing, "edit.edit") {
                if (loaded != null) editing = true else if (!loading) scope.launch { load() }
            }
            Spacer(Modifier.weight(1f))
            if (dirty) DMono("● " + Msg.android_files_unsaved, dcs.tertiary, 12, Modifier.padding(end = 8.dp).testTag("edit.dirty"))
            DBtn(Msg.android_files_save, true, enabled = canSave, busy = busy, modifier = Modifier.testTag("edit.save")) { save(false) }
        }
        if (conflict != null) Row(Modifier.fillMaxWidth().background(dcs.errorContainer).padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            DMono(Msg.android_files_conflict, dcs.onErrorContainer, 12, Modifier.weight(1f))
            DBtn(Msg.android_files_reload, false, !busy && !loading, small = true) { scope.launch { load() } }
            Spacer(Modifier.width(6.dp))
            DBtn(Msg.android_files_overwrite, false, !busy && !loading, small = true, danger = true) { save(true) }
        }
        if (note.isNotEmpty() && (conflict == null || note == Msg.android_file_bad)) DMono(note, dcs.onSurfaceVariant, 11, Modifier.padding(horizontal = 12.dp).testTag("edit.note"))
        DLine()
        if (editing) {
            BasicTextField(text, { text = it }, Modifier.fillMaxSize().padding(12.dp).testTag("edit.field"), readOnly = loading,
                textStyle = androidx.compose.ui.text.TextStyle(color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp),
                cursorBrush = androidx.compose.ui.graphics.SolidColor(dcs.primary))
        } else {
            Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(12.dp).testTag("preview.text")) {
                if (ext(path) == "md" || ext(path) == "markdown") MdText(text.text, thread = thread.id, soft = true, basePath = path) else Text(streamed(text.text), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp)
            }
        }
    }
}

@Composable
private fun PdfPreview(b: ByteArray) {
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val scope = rememberCoroutineScope()
    val listState = androidx.compose.foundation.lazy.rememberLazyListState()
    val file = remember(b) { java.io.File(ctx.cacheDir, "preview.pdf").also { it.writeBytes(b) } }
    val pfd = remember(b) { runCatching { android.os.ParcelFileDescriptor.open(file, android.os.ParcelFileDescriptor.MODE_READ_ONLY) }.getOrNull() }
    val renderer = remember(b) { pfd?.let { runCatching { android.graphics.pdf.PdfRenderer(it) }.getOrNull() } }
    val renderLock = remember(b) { Any() }
    val cache = remember(b) { android.util.LruCache<Int, androidx.compose.ui.graphics.ImageBitmap>(12) }
    val aspects = remember(b) { mutableStateMapOf<Int, Float>() }
    var closed by remember(b) { mutableStateOf(false) }
    DisposableEffect(b) {
        onDispose {
            closed = true
            synchronized(renderLock) {
                runCatching { renderer?.close() }
                runCatching { pfd?.close() }
            }
        }
    }
    if (renderer == null) { DMono(Msg.android_pdf_bad, dcs.error, 12, Modifier.padding(16.dp)); return }
    val count = renderer.pageCount
    val currentPage by remember { derivedStateOf { (listState.firstVisibleItemIndex + 1).coerceIn(1, count.coerceAtLeast(1)) } }
    Column(Modifier.fillMaxSize().testTag("preview.pdf")) {
        Row(Modifier.fillMaxWidth().padding(8.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            DBtn("‹", false, currentPage > 1) { scope.launch { listState.animateScrollToItem((currentPage - 2).coerceAtLeast(0)) } }
            DMono(Msg.android_pdf_page(currentPage, count), dcs.onSurface, 12)
            DBtn("›", false, currentPage < count) { scope.launch { listState.animateScrollToItem(currentPage.coerceAtMost(count - 1)) } }
        }
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            items(count, key = { it }) { idx ->
                var bmp by remember(b, idx) { mutableStateOf(cache.get(idx)) }
                LaunchedEffect(b, idx) {
                    if (bmp == null) {
                        val rendered = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                            synchronized(renderLock) {
                                if (closed) return@synchronized null
                                runCatching {
                                    renderer.openPage(idx).use { p ->
                                        val ratio = (p.width.toFloat() / p.height.coerceAtLeast(1)).coerceIn(0.3f, 3.0f)
                                        aspects[idx] = ratio
                                        val w = 1080
                                        val h = (w / ratio).toInt().coerceIn(64, 4096)
                                        android.graphics.Bitmap.createBitmap(w, h, android.graphics.Bitmap.Config.ARGB_8888).also {
                                            it.eraseColor(android.graphics.Color.WHITE)
                                            p.render(it, null, null, android.graphics.pdf.PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                                        }.asImageBitmap()
                                    }
                                }.getOrNull()
                            }
                        }
                        if (rendered != null) {
                            cache.put(idx, rendered)
                            bmp = rendered
                        }
                    }
                }
                val ratio = aspects[idx] ?: (595f / 842f)
                val img = bmp
                if (img != null) {
                    Image(
                        img,
                        null,
                        Modifier.fillMaxWidth().border(1.dp, dcs.outlineVariant),
                        contentScale = ContentScale.FillWidth,
                    )
                } else {
                    Box(
                        Modifier.fillMaxWidth().aspectRatio(ratio).background(Color.White).border(1.dp, dcs.outlineVariant),
                        contentAlignment = Alignment.Center,
                    ) {
                        DMono("${idx + 1}", dcs.onSurfaceVariant, 12)
                    }
                }
            }
        }
    }
}

/** Split's choice per thread, Board (false) or 3D (true): kept while the app runs, across tabs and threads. */
private val splitThree = androidx.compose.runtime.snapshots.SnapshotStateMap<String, Boolean>()

// ---- Split: the schematic, and the board or its 3D model (stacked in portrait, side by side in landscape). On a phone the board and 3D take
// turns in one pane (the person, 2026-11-04/05: layout XOR 3D on phones, all three only on the desktop); Board/3D on that pane switches, per thread.
@Composable
private fun SplitTab(
    thread: DThread,
    files: DataClient.ProjectFiles?,
    board: DataClient.BoardRow? = null,
    sheetPick: String = "",
    sheetInstance: String = "",
    sheetNameHint: String = "",
    standaloneRoot: String = "",
    sheets: List<DataClient.Sheet> = emptyList(),
    onSheet: (String, String) -> Unit = { _, _ -> },
) {
    val three = splitThree[thread.id] == true
    val root = files?.root.orEmpty()
    // a board picked in the viewer: its file and the schematic beside it are the panes' sources, keyed by their paths ("" the project's own)
    val bp = board?.pcb.orEmpty(); val sp = board?.sch.orEmpty()
    val schAt = normalizeWatchPath(sheetPick.ifEmpty { sp }, root)
    val watchTree = standaloneRoot.ifEmpty { sp }
    val currentSchFile = schAt.ifEmpty { sheets.firstOrNull()?.file ?: files?.sch.orEmpty() }
    // asked again once the line is back: the hub forgets what a connection watched when it closes
    LaunchedEffect(thread.id, root, bp, sheetPick, watchTree, DataClient.conn == DataClient.Conn.ONLINE) {
        if (root.isNotEmpty()) runCatching { DataClient.watch(thread.id, "split", path = normalizeWatchPath(sheetPick, root), board = bp, tree = watchTree, root = root) }
    }
    val plots = DataClient.plots
    val seen = plots.frame to plots.mesh   // the store changes on each frame: read it so the panes follow
    val sch = plots.cachedFrame("1|$root|$schAt"); val brd = plots.cachedFrame("0|$root|$bp"); val mdl = plots.cachedMesh("2|$root|$bp")
    val sheetHits = remember(sheets, currentSchFile, sheetInstance, sheetNameHint, root, sch?.key, sch?.none) {
        if (sch != null && sch.none.isEmpty()) sheetHitsFor(sheets, currentSchFile, sheetInstance, root, sheetNameHint) else emptyList()
    }
    // the parts that stream in after the board model, as the 3D tab draws them (Split showed the bare board only)
    val prt = mdl?.let { m -> plots.parts.parts?.takeIf { it.key == m.key } }
    val bg = dcs.background.toArgb() and 0xFFFFFF
    // a tap in any pane: what it is, and its part lit on the schematic and the board, its net on the board (the desktop's cross-probe)
    val scope = rememberCoroutineScope()
    var info by remember(thread.id) { mutableStateOf("") }
    var lit by remember(thread.id) { mutableStateOf<Map<String, List<String>>>(emptyMap()) }
    var pickSeq by remember(thread.id) { mutableIntStateOf(0) }
    LaunchedEffect(schAt, bp) { pickSeq++; info = ""; lit = emptyMap() }
    val tap: (String, Int, Int) -> Unit = { key, at, idx ->
        val seq = ++pickSeq
        scope.launch {
            val got = runCatching { DataClient.info(key, at, idx) }.getOrDefault("").ifEmpty { Msg.android_viewer_piece("$at,$idx") }
            if (seq != pickSeq) return@launch
            info = got
            val light = Probe.light(got, listOf("1|$root|$schAt", "0|$root|$bp"))
            if (seq == pickSeq) lit = light
        }
    }
    val clear = { pickSeq++; info = ""; lit = emptyMap() }
    val schGone = coversLastDrawing(three = false, frame = sch)
    LaunchedEffect(schGone) { if (schGone) clear() }
    val openSheetFromSplit: (String, String) -> Unit = { id, name -> clear(); onSheet(id, name) }
    val showFallbackBar = sheets.size <= 1 && sheetPick.isNotEmpty() &&
        (standaloneRoot.isEmpty() || !sheetFileMatches(sheetPick, standaloneRoot, root))
    Column(Modifier.fillMaxSize().testTag("split")) {
        if (sheets.size > 1) SheetPicker(sheets, currentSchFile, sheetInstance, root, sheetNameHint) { picked ->
            openSheetFromSplit(picked.id, picked.name)
        } else if (showFallbackBar) {
            PickerHead(
                what = Msg.android_viewer_sheet,
                name = sheetNameHint.ifEmpty { sheetPick.substringAfterLast('/') },
                sub = "",
                tag = "viewer.sheets",
                leadingAction = {
                    Box(
                        Modifier.size(36.dp).clip(dShape).clickable { openSheetFromSplit("", "") }.testTag("viewer.sheets.up"),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(Icons.Default.ArrowUpward, Msg.android_viewer_sheet, tint = dcs.primary, modifier = Modifier.size(18.dp))
                    }
                },
            ) { openSheetFromSplit("", "") }
        }
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val panes: @Composable (Modifier) -> Unit = { m ->
                SplitPane(
                    "Schematic",
                    thread.id + "|split|sch|" + schAt,
                    sch,
                    null,
                    false,
                    bg,
                    if (root.isEmpty() || (files?.sch.isNullOrEmpty() && board == null && sheetPick.isEmpty())) Msg.android_viewer_nosch else "",
                    m,
                    lit = lit["1|$root|$schAt"].orEmpty(),
                    tap = tap,
                    untap = clear,
                    sheetHits = sheetHits,
                    onSheet = { id -> openSheetFromSplit(id, "") },
                )
                val pick: @Composable (Modifier) -> Unit = { a -> Row(a.padding(4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    ViewChip(Msg.viewer_board, !three, "split.pick.board") { splitThree[thread.id] = false }; ViewChip(Msg.viewer_solid, three, "split.pick.3d") { splitThree[thread.id] = true } } }
                if (three) SplitPane("3D", thread.id + "|split|3d", brd, mdl, true, bg, if (files?.pcb.isNullOrEmpty() && board == null) Msg.android_viewer_noboard else "", m, pick, lit["0|$root|$bp"].orEmpty(), tap, clear, prt)
                else SplitPane("Board", thread.id + "|split|brd", brd, null, false, bg, if (files?.pcb.isNullOrEmpty() && board == null) Msg.android_viewer_noboard else "", m, pick, lit["0|$root|$bp"].orEmpty(), tap, clear)
            }
            if (maxWidth > maxHeight) Row(Modifier.fillMaxSize()) { panes(Modifier.weight(1f).fillMaxHeight()) }
            else Column(Modifier.fillMaxSize()) { panes(Modifier.weight(1f).fillMaxWidth()) }
            if (info.isNotEmpty()) {
                val openTarget = Probe.sheetTarget(info, sheets, currentSchFile, sheetInstance, root, sheetNameHint)
                ProbeCard(
                    info = info,
                    lit = lit.values.sumOf { it.size },
                    modifier = Modifier.align(Alignment.BottomCenter),
                    onOpenSheet = openTarget?.let { (id, name) -> { openSheetFromSplit(id, name) } },
                    close = clear,
                )
            }
        }
    }
}

/** Over a surface whose drawing is not to be seen: it takes the touches too, or a tap would pick a part or open a sheet under it. */
@Composable
private fun DrawingCover() {
    Box(Modifier.fillMaxSize().background(dcs.background).pointerInput(Unit) {
        awaitPointerEventScope { while (true) awaitPointerEvent().changes.forEach { it.consume() } }
    })
}

@Composable
private fun PlotRetry(frame: PlotFrame, modifier: Modifier) {
    Column(modifier.padding(12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        DMono(Msg.ios_plot_badref, dcs.onSurfaceVariant, 12, Modifier.padding(8.dp))
        Button(onClick = { DataClient.plots.retry(frame.key) }, modifier = Modifier.testTag("viewer.retry")) { Text(Msg.tools_retry) }
    }
}

@Composable
private fun SplitPane(label: String, source: String, frame: PlotFrame?, mesh: MeshFrame?, three: Boolean, bg: Int, none: String, modifier: Modifier, pick: (@Composable (Modifier) -> Unit)? = null,
                      lit: List<String> = emptyList(), tap: (String, Int, Int) -> Unit = { _, _, _ -> }, untap: () -> Unit = {}, parts: PartsFrame? = null,
                      sheetHits: List<SheetHit> = emptyList(), onSheet: (String) -> Unit = {}) {
    val tapNow by rememberUpdatedState(tap); val untapNow by rememberUpdatedState(untap); val frameNow by rememberUpdatedState(frame); val onSheetNow by rememberUpdatedState(onSheet)
    val vbg = viewerBackdrop()   // the 3D background: the setting, or the theme's (redraws when either changes)
    val aeLight = !appDark()
    Box(modifier.border(BorderStroke(1.dp, dcs.outlineVariant)).background(dcs.background)) {
        AndroidView(factory = { PlotSurface(it).also { s -> s.defaultBg(bg) } }, modifier = Modifier.fillMaxSize().testTag("split.$label"), onRelease = { it.releaseGl() }, update = { s ->
            s.defaultBg(bg)
            s.bindSource(source); s.setThree(three)
            s.backdrop(vbg)
            if (frame != null && frame.none.isEmpty()) s.show(frame, AeTheme.background(aeLight, frame.key), 0x1f6f43, AeTheme.look(aeLight, frame.key))
            if (three) { s.mesh(mesh); s.parts(parts) }
            s.sheetHits = sheetHits
            s.onSheet = { id -> onSheetNow(id) }
            s.onPick = { p ->
                val f = frameNow
                if (p == null || f == null || f.none.isNotEmpty()) untapNow() else tapNow(f.key, p.first, p.second)
            }
            s.markAll(lit)
        })
        if (coversLastDrawing(three, frame)) DrawingCover()
        DMono(tabLabel(label).uppercase(), dcs.onSurfaceVariant, 10, Modifier.align(Alignment.TopStart).padding(6.dp))
        val say = if (none.isNotEmpty()) none else frame?.none.orEmpty()
        if (frame?.badReference == true) PlotRetry(frame, Modifier.align(Alignment.Center))
        else if (say.isNotEmpty()) DMono(Tr.t(say), dcs.onSurfaceVariant, 11, Modifier.align(Alignment.Center).padding(12.dp), lines = 4)
        else if (frame == null && (!three || mesh == null)) CircularProgressIndicator(Modifier.align(Alignment.Center).size(24.dp))
        pick?.invoke(Modifier.align(Alignment.TopEnd))
    }
}

// ---- Diff: the thread's working changes, unified, + green and - red
@Composable
private fun DiffTab(thread: DThread) {
    var diff by remember { mutableStateOf<String?>(null) }
    var nogit by remember { mutableStateOf("") }
    var err by remember { mutableStateOf("") }
    var n by remember { mutableIntStateOf(0) }
    // the Diff page the hub lays out (feature codereview: DataReviewDiff.kt). An older hub, or one whose viewer.review does not answer,
    // keeps the unified text below; Refresh asks for the page again.
    var gone by remember(thread.id, n) { mutableStateOf(false) }
    val review = DataClient.has("codereview") && !gone
    var changed by remember(thread.id) { mutableStateOf(false) }
    LaunchedEffect(thread.id, n, review) { if (review) return@LaunchedEffect; diff = null; err = ""; runCatching { DataClient.diff(thread.id) }.onSuccess { diff = it.first; nogit = it.second }.onFailure { err = it.message ?: "" } }
    // the desktop Diff header's Commit & push and PR (no Revert from a phone): each asks first; git's answer stays under the header
    var asking by remember { mutableStateOf("") }; var acting by remember { mutableStateOf(false) }; var said by remember(thread.id) { mutableStateOf("") }; var saidBad by remember(thread.id) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val canAct = (if (review) changed else !diff.isNullOrBlank() && nogit.isEmpty()) && !acting && !thread.id.contains('~')
    if (asking.isNotEmpty()) AlertDialog(onDismissRequest = { asking = "" }, shape = dShapeDialog,
        title = { Text(streamed(if (asking == "commit_push") Msg.palette_commit else Msg.android_diff_pr), fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold) },
        text = { Text(streamed(if (asking == "commit_push") Msg.android_diff_commit_ask else Msg.android_diff_pr_ask), fontFamily = BpUi, fontSize = 14.sp) },
        confirmButton = { DBtn(if (asking == "commit_push") Msg.palette_commit else Msg.android_diff_pr, true, modifier = Modifier.testTag("diff.act.confirm")) { val a = asking; asking = ""; acting = true; said = ""; saidBad = false
            scope.launch { said = try { DataClient.gitAct(thread.id, a) } catch (e: Exception) { saidBad = true; e.message ?: Msg.android_failed_generic } finally { acting = false }; n++ } } },
        dismissButton = { DBtn(Msg.common_cancel, false, modifier = Modifier.testTag("diff.act.cancel")) { asking = "" } })
    Column(Modifier.fillMaxSize()) {
        // the page the hub lays out has one row of its own: Commit & push, PR and Refresh are in its menu
        if (!review) Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            DMono(Msg.android_changes_head, dcs.onSurfaceVariant, 11, Modifier.weight(1f).padding(start = 4.dp))
            DBtn(Msg.palette_commit, false, canAct, Modifier.testTag("diff.commit"), small = true) { asking = "commit_push" }
            DBtn(Msg.android_diff_pr, false, canAct, Modifier.testTag("diff.pr"), small = true) { asking = "commit_push_pr" }
            DBtn(Msg.common_refresh, false, modifier = Modifier.testTag("diff.refresh"), small = true) { n++ }
        }
        if (said.isNotEmpty()) androidx.compose.foundation.text.selection.SelectionContainer { DMono(Tr.t(said), if (saidBad || said.lines().any { it.startsWith("error") }) dcs.error else dcs.onSurfaceVariant, 11, Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 12.dp, vertical = 4.dp).testTag("diff.act.said"), lines = 6) }
        if (!review || said.isNotEmpty()) DLine()
        val d = diff
        if (review) ReviewDiff(thread, n, listOf(
            DiffTool(Msg.palette_commit, "diff.commit", canAct) { asking = "commit_push" },
            DiffTool(Msg.android_diff_pr, "diff.pr", canAct) { asking = "commit_push_pr" },
            DiffTool(Msg.common_refresh, "diff.refresh", true) { n++ },
        ), { changed = it }) { gone = true }
        else when {
            err.isNotEmpty() -> DMono(Tr.t(err), dcs.error, 12, Modifier.padding(16.dp))
            d == null -> CircularProgressIndicator(Modifier.padding(24.dp))
            nogit.isNotEmpty() -> DMono(Msg.android_diff_nogit, dcs.onSurfaceVariant, 12, Modifier.padding(16.dp).testTag("diff.nogit"), lines = 4)
            d.isBlank() -> DMono(Msg.android_diff_none, dcs.onSurfaceVariant, 12, Modifier.padding(16.dp).testTag("diff.none"))
            else -> DiffFiles(thread, d)
        }
    }
}

/** The changed files (DiffModel): totals, then per file a header that folds and its numbered, wrapped lines. */
@Composable
private fun DiffFiles(thread: DThread, d: String) {
    val p = remember(d) { DiffModel.parse(d) }
    // gutter digits per file: 4, more when a file's numbers are longer
    val digits = remember(p) { p.files.map { f -> maxOf(4, f.lines.maxOfOrNull { maxOf(it.old, it.new) }?.toString()?.length ?: 0) } }
    val open = remember(thread.id) { mutableStateMapOf<String, Boolean>() }
    val small = p.files.size <= 3
    // open by default when few files or a short one; a file past the line cap (nothing of it kept) starts folded
    fun isOpen(f: DiffModel.File) = open[f.path] ?: ((small || f.lines.size <= 80) && !(f.cut && f.lines.isEmpty()))
    val ok = dok; val bad = dcs.error
    // counts as plain digits (as the desktop writes them), so the +/− parts can be found and coloured
    val sum = if (p.files.size == 1) Msg.mobile_diff_summary_one("${p.added}", "${p.removed}") else Msg.mobile_diff_summary("${p.files.size}", "${p.added}", "${p.removed}")
    val sumText = remember(sum, ok, bad) {
        androidx.compose.ui.text.buildAnnotatedString {
            append(sum)
            val a = "+${p.added}"; val i = sum.lastIndexOf(a); if (i >= 0) addStyle(androidx.compose.ui.text.SpanStyle(color = ok), i, i + a.length)
            val r = "−${p.removed}"; val j = sum.lastIndexOf(r); if (j >= 0) addStyle(androidx.compose.ui.text.SpanStyle(color = bad), j, j + r.length)
        }
    }
    Text(streamed(sumText), Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).testTag("diff.summary"), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
    DLine()
    val density = androidx.compose.ui.platform.LocalDensity.current
    LazyColumn(Modifier.fillMaxSize().testTag("diff.list")) {
        p.files.forEachIndexed { i, f ->
            val shown = isOpen(f)
            item(key = "f:$i") { DiffFileHead(thread.id, f, i, shown) { open[f.path] = !shown } }
            if (shown) {
                val w = with(density) { (digits[i] * 6 + 4).sp.toDp() }
                items(f.lines.size, key = { j -> "l:$i:$j" }) { j -> DiffLineRow(f.lines[j], w) }
                if (f.cut) item(key = "c:$i") { DMono(Msg.gpui_c_diff_cut, dcs.onSurfaceVariant, 12, Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).testTag("diff.cut.$i"), lines = 2) }
            }
        }
    }
}

@Composable
private fun DiffFileHead(tid: String, f: DiffModel.File, i: Int, shown: Boolean, toggle: () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth().heightIn(min = 44.dp).background(dcs.surfaceVariant).clickable(onClick = toggle).padding(horizontal = 8.dp, vertical = 6.dp).testTag("diff.file.$i"), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (shown) Icons.Filled.ExpandMore else Icons.Filled.ChevronRight, null, Modifier.size(16.dp), tint = dcs.onSurfaceVariant)
            Spacer(Modifier.width(6.dp))
            // the folder dim and cut at its end, the file name bold: a long path keeps its name (a middle ellipsis)
            val cut = f.path.lastIndexOf('/')
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                // (aligned to its end: a cut folder's "…" sits against the name, with no gap)
                if (cut >= 0) Text(streamed(f.path.substring(0, cut + 1)), Modifier.weight(1f, fill = false), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis, textAlign = androidx.compose.ui.text.style.TextAlign.End)
                Text(streamed(f.path.substring(cut + 1)), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            }
            Spacer(Modifier.width(8.dp))
            EditorMenu(tid, f.path, f.lines.firstOrNull { it.new > 0 }?.new ?: 1)
            val word = when (f.state) { "new" -> Msg.mobile_diff_new; "deleted" -> Msg.mobile_diff_deleted; "renamed" -> Msg.mobile_diff_renamed; "binary" -> Msg.mobile_diff_binary; else -> "" }
            if (word.isNotEmpty()) DMono(word, dcs.onSurfaceVariant, 11)
            else {
                DMono("+${f.added}", dok, 11); Spacer(Modifier.width(6.dp)); DMono("−${f.removed}", dcs.error, 11)
            }
        }
        DLine()
    }
}

@Composable
private fun DiffLineRow(l: DiffModel.Line, gutter: androidx.compose.ui.unit.Dp) {
    val (bg, fg) = when (l.kind) {
        '+' -> dok.copy(alpha = .12f) to dcs.onSurface
        '-' -> dcs.error.copy(alpha = .12f) to dcs.onSurface
        '@' -> dcs.surfaceVariant to dcs.primary
        '\\' -> Color.Transparent to dcs.onSurfaceVariant   // dim, still readable on the dark theme (it carries the too-big counts)
        else -> Color.Transparent to dcs.onSurface
    }
    val text = when (l.kind) { '+', '-', ' ' -> "${l.kind}${l.text}"; else -> l.text }
    Row(Modifier.fillMaxWidth().background(bg).padding(end = 8.dp)) {
        listOf(l.old, l.new).forEach { n ->
            Text(streamed(if (n > 0) "$n" else ""), Modifier.width(gutter).padding(top = 2.dp), color = dfaint, fontFamily = BpMono, fontSize = 10.sp, maxLines = 1, softWrap = false,
                textAlign = androidx.compose.ui.text.style.TextAlign.End)
        }
        Spacer(Modifier.width(8.dp))
        Text(streamed(text.ifEmpty { " " }), Modifier.weight(1f).padding(vertical = 1.dp), color = fg, fontFamily = BpMono, fontSize = 12.sp, softWrap = true)
    }
}

// ---- Review: the BOM, the design checks (with the checklist's boxes), the thread's comments and the newest release made (its drawings and files)
@Composable
private fun ReviewTab(thread: DThread) {
    var page by remember { mutableStateOf("Checks") }
    val shares = LocalShares.current
    ShareOrigin { page }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(horizontal = 8.dp, vertical = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf("Checks" to Msg.review_checks, "BOM" to Msg.review_bom, "Comments" to Msg.review_comments, "Release" to Msg.review_release).forEach { (p, l) ->
                DBtn(l, page == p, modifier = Modifier.testTag("review.page.$p")) { shares.onOriginChange(page, p); page = p }
            }
        }
        DLine()
        when (page) { "BOM" -> ReportPage(thread, "bom", false); "Comments" -> CommentsPage(thread); "Release" -> ReportPage(thread, "release", false); else -> ReportPage(thread, "checks", true) }
    }
}
@Composable
private fun ReportPage(thread: DThread, kind: String, ticks: Boolean) {
    val scope = rememberCoroutineScope()
    var rep by remember(kind) { mutableStateOf<DataClient.Report?>(null) }
    var tasks by remember(kind) { mutableStateOf<List<DataClient.Task>>(emptyList()) }
    var err by remember(kind) { mutableStateOf("") }
    var run by remember(kind) { mutableIntStateOf(0) }
    LaunchedEffect(thread.id, kind, run) { rep = null; err = ""; runCatching { DataClient.reviewPage(thread.id, kind) }.onSuccess { rep = it; tasks = it.tasks }.onFailure { err = it.message ?: "" } }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(12.dp).testTag("review.$kind"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        DBtn(if (ticks) Msg.android_checks_run else Msg.common_refresh, false, modifier = Modifier.testTag("review.run")) { run++ }
        val r = rep
        if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 12)
        if (r == null && err.isEmpty()) CircularProgressIndicator()
        r?.let {
            if (it.line.isNotEmpty()) DText(Tr.t(it.line), dcs.primary, 13, bold = true)
            if (it.gate.isNotEmpty()) DMono(Tr.t(it.gate), dcs.onSurfaceVariant, 11)
            if (it.err.isNotEmpty()) DMono(Tr.t(it.err), dcs.error, 12)
            if (it.md.isNotEmpty()) MdText(it.md, thread = thread.id)
            if (ticks) tasks.forEachIndexed { i, t ->
                Row(Modifier.fillMaxWidth().clickable { scope.launch { runCatching { DataClient.tick(thread.id, i) }.onSuccess { n -> if (n.isNotEmpty()) tasks = n } } }.padding(vertical = 6.dp).testTag("review.task.$i"), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(16.dp).border(BorderStroke(1.dp, dcs.outlineVariant)).background(if (t.done) dcs.primary else dcs.surfaceVariant)); Spacer(Modifier.width(10.dp))
                    Text(streamed(t.text), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp)
                }
            }
            if (it.md.isEmpty() && it.line.isEmpty() && it.err.isEmpty() && tasks.isEmpty()) DText(Msg.android_nothing, dcs.onSurfaceVariant, 13)
        }
    }
}
@Composable
private fun CommentsPage(thread: DThread) = key(DataClient.usingKey, thread.id) {
    val scope = rememberCoroutineScope()
    var list by remember { mutableStateOf<List<DataClient.Comment>?>(null) }
    val box = remember { DataClient.box("review-comment/${thread.id}") }
    var draft by remember { mutableStateOf(DataClient.draft(box)) }
    var adding by remember { mutableStateOf(false) }
    var err by remember { mutableStateOf("") }
    suspend fun load() { runCatching { DataClient.comments(thread.id) }.onSuccess { list = it }.onFailure { err = it.message ?: "" } }
    LaunchedEffect(thread.id) { load() }
    Column(Modifier.fillMaxSize()) {
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(12.dp).testTag("review.comments"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 12)
            val l = list
            if (l == null) CircularProgressIndicator() else if (l.isEmpty()) DText(Msg.android_comments_none, dcs.onSurfaceVariant, 13)
            l?.filter { it.parent.isEmpty() }?.forEach { c ->
                Column(Modifier.fillMaxWidth().clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, if (c.resolved) dcs.outlineVariant else dcs.primary.copy(alpha = .6f)), dShapeCard).padding(10.dp)) {
                    Row { DMono((c.by.ifEmpty { Msg.android_you }) + if (c.resolved) " · " + Msg.android_resolved else "", dcs.onSurfaceVariant, 11, Modifier.weight(1f))
                        DText(if (c.resolved) Msg.android_reopen else Msg.android_resolve, dcs.primary, 12, bold = true, lines = 1, modifier = Modifier.clickable { scope.launch { runCatching { DataClient.comment(thread.id, if (c.resolved) "reopen" else "resolve") { put("id", c.id) } }; load() } }.testTag("review.resolve.${c.id}")) }
                    Text(streamed(c.text), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, modifier = Modifier.padding(top = 4.dp))
                    l.filter { it.parent == c.id }.forEach { r -> Text(streamed("↳ " + r.text), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp, modifier = Modifier.padding(top = 4.dp)) }
                }
            }
        }
        DLine()
        Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant).padding(8.dp), verticalAlignment = Alignment.Bottom) {
            Box(Modifier.weight(1f)) { DField(draft, { draft = it; DataClient.setDraft(box, it) }, Msg.android_comment_hint, Modifier.testTag("review.composer"), 4) }
            Spacer(Modifier.width(8.dp))
            DBtn(Msg.common_add, true, !adding && draft.isNotBlank(), Modifier.testTag("review.add")) {
                val sent = draft
                adding = true
                err = ""
                scope.launch {
                    try {
                        DataClient.comment(thread.id, "add") { put("text", sent) }
                        DataClient.boxSent(box, sent)
                        if (draft == sent) draft = ""
                        load()
                    } catch (e: Exception) { err = e.message ?: Msg.android_failed_generic }
                    finally { adding = false }
                }
            }
        }
    }
}

/** An address as typed: with a scheme it is as it is; a local or numeric host (localhost, 127.x, 10.x, 192.168.x, host:port) is http, anything else https. */
internal fun pageUrl(t: String): String {
    val u = t.trim(); if ("://" in u) return u
    val host = u.substringBefore('/')
    val local = host.startsWith("localhost") || Regex("^(127|10)\\.[0-9.]+(:[0-9]+)?$|^192\\.168\\.[0-9.]+(:[0-9]+)?$").matches(host) || Regex(":[0-9]+$").containsMatchIn(host)
    return (if (local) "http://" else "https://") + u
}

/** The cross-probe (the desktop's plotview.rs `cross_probe`): a tapped piece's part (`ref`) lit on every plot given, its net on the boards' (a schematic's info has no nets). */
object Probe {
    /** `name=value` of the piece's info (`kind;net=GND;ref=R1`): its first piece's, when the info holds several. */
    fun field(info: String, name: String): String = info.substringBefore('\u0000').split(';').firstNotNullOfOrNull { f -> f.trim().takeIf { it.startsWith("$name=") }?.substringAfter('=') }.orEmpty()
    suspend fun light(info: String, keys: List<String>): Map<String, List<String>> {
        val ref = part(info); val net = field(info, "net")
        return keys.filter { it.isNotEmpty() }.associateWith { k ->
            buildList {
                if (ref.isNotEmpty()) addAll(runCatching { DataClient.probe(k, "ref", ref) }.getOrDefault(emptyList()))
                if (net.isNotEmpty() && k.startsWith("0|")) addAll(runCatching { DataClient.probe(k, "net", net) }.getOrDefault(emptyList()))
            }.distinct()
        }
    }
    /** The part a piece belongs to: its `ref`, or a schematic pin's `symbol`. */
    fun part(info: String) = field(info, "ref").ifEmpty { field(info, "symbol") }
    /** The card's two lines: what it is (and its part), then the rest of its fields (net, layer, width…); `g`, the hub's net group id, is not for reading. */
    fun lines(info: String): Pair<String, String> {
        val fs = info.substringBefore('\u0000').split(';').map { it.trim() }.filter { it.isNotEmpty() }
        val kind = fs.firstOrNull { '=' !in it }.orEmpty(); val ref = part(info)
        val head = listOf(kind, ref).filter { it.isNotEmpty() }.joinToString(" · ").ifEmpty { fs.firstOrNull().orEmpty() }
        val rest = fs.filter { '=' in it && !it.startsWith("ref=") && !it.startsWith("symbol=") && !it.startsWith("g=") && !it.startsWith("datasheet=") }.joinToString(" · ") { it.substringBefore('=') + " " + it.substringAfter('=') }
        return head to rest
    }
    /** When the tapped piece is a hierarchical sheet symbol (`sheet;name=...;file=...`), resolve its target sheet id (or normalized absolute path) and display name. */
    fun sheetTarget(
        info: String,
        sheets: List<DataClient.Sheet>,
        currentFile: String,
        instanceId: String = "",
        root: String = "",
        nameHint: String = "",
    ): Pair<String, String>? {
        val fs = info.substringBefore('\u0000').split(';').map { it.trim() }.filter { it.isNotEmpty() }
        val kind = fs.firstOrNull { '=' !in it }.orEmpty()
        if (kind != "sheet") return null
        val rawFile = field(info, "file").trim()
        val name = field(info, "name").trim()
        if (rawFile.isEmpty()) return null
        val resolved = resolveProjectSheetPath(rawFile, currentFile, root) ?: return null
        val children = childSheetsOf(sheets, currentFile, instanceId, root, nameHint)
        val matched = children.firstOrNull { name.isNotEmpty() && it.name == name && sheetFileMatches(it.file, resolved, root) }
            ?: children.firstOrNull { sheetFileMatches(it.file, resolved, root) }
            ?: if (children.isEmpty()) {
                sheets.firstOrNull { !it.cycle && name.isNotEmpty() && it.name == name && sheetFileMatches(it.file, resolved, root) }
                    ?: sheets.firstOrNull { !it.cycle && sheetFileMatches(it.file, resolved, root) }
            } else null
        if (matched != null) return matched.id to matched.name.ifEmpty { name.ifEmpty { matched.file.substringAfterLast('/') } }
        return resolved to name.ifEmpty { resolved.substringAfterLast('/') }
    }
    /** A part's links (issue #2581), as the desktop's card (screens/viewer.rs `card_links`): its datasheet when the hub gave a web address, and a
     *  search for its LCSC number, else its part number. (true: the datasheet, false: the search) to the address. */
    fun links(info: String): List<Pair<Boolean, String>> = buildList {
        val ds = field(info, "datasheet").trim()
        if ((ds.startsWith("https://") || ds.startsWith("http://")) && ds.none { it.isWhitespace() }) add(true to ds)
        val lcsc = field(info, "lcsc").trim(); val mpn = field(info, "mpn").trim()
        val q = { t: String -> java.net.URLEncoder.encode(t, "UTF-8") }
        if (lcsc.isNotEmpty()) add(false to "https://www.lcsc.com/search?q=${q(lcsc)}") else if (mpn.isNotEmpty()) add(false to "https://www.google.com/search?q=${q(mpn)}")
    }
}

/** What was tapped, small (the person: the cross-probe's popup took too much room, 11-04): two lines and how many pieces are lit; × closes it and the light. */
@Composable
private fun ProbeCard(
    info: String,
    lit: Int,
    modifier: Modifier,
    onOpenSheet: (() -> Unit)? = null,
    close: () -> Unit,
) {
    val (head, rest) = Probe.lines(info)
    // the words can be selected (a long press), and Copy takes them all: what was picked and its values (the person: the value at the foot should copy)
    Row(modifier.fillMaxWidth().clip(dShapeCard).background(dcs.surfaceVariant.copy(alpha = .94f)).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(start = 12.dp, top = 6.dp, bottom = 6.dp).testTag("viewer.info"), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f)) { androidx.compose.foundation.text.selection.SelectionContainer { Column {
            Text(streamed(head), color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp, fontWeight = androidx.compose.ui.text.font.FontWeight.Bold, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            if (rest.isNotEmpty() || lit > 1) Text(streamed(listOf(rest, if (lit > 1) Msg.android_probe_lit(lit) else "").filter { it.isNotEmpty() }.joinToString(" · ")), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp, maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        } } }
        if (onOpenSheet != null) {
            DBtn(Msg.viewer_sheet_open, true, small = true, modifier = Modifier.padding(start = 6.dp).testTag("viewer.info.open_sheet"), onClick = onOpenSheet)
        }
        val uri = androidx.compose.ui.platform.LocalUriHandler.current
        for ((sheet, url) in Probe.links(info)) Box(Modifier.size(44.dp).clickable { runCatching { uri.openUri(url) } }.testTag(if (sheet) "viewer.info.datasheet" else "viewer.info.search"), contentAlignment = Alignment.Center) {
            Icon(if (sheet) Icons.Default.Description else Icons.Default.Search, if (sheet) Msg.gpui_c_card_datasheet else Msg.gpui_c_card_search_part, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp))
        }
        Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) { CopyButton(listOf(head, rest).filter { it.isNotEmpty() }.joinToString("\n"), tag = "viewer.info.copy", size = 18) }
        Box(Modifier.size(44.dp).clickable(onClick = close).testTag("viewer.info.close"), contentAlignment = Alignment.Center) { Icon(Icons.Default.Close, Msg.common_close, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp)) }
    }
}
