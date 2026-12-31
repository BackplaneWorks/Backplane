package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

/** Live signal badge from the hub's `viewer.rail` entry (empty text = live dot; non-empty = compact pill). */
data class ViewerRailBadge(
    val text: String = "",
    val tone: String = "accent",
) {
    val isDot: Boolean get() = text.isEmpty()
}

/** One entry from the hub's `viewer.rail` reply (`present::rail::rail`, feature `rail`). */
data class ViewerRailEntry(
    val id: String,
    val label: String,
    val group: String,
    val state: String,
    val why: String = "",
    val fold: Boolean = false,
    val under: String = "",
    val badge: ViewerRailBadge? = null,
)

/** Authoritative design-source presence from `viewer.rail`'s `has` object (independent of `page`). */
data class ViewerRailHas(
    val board: Boolean,
    val schematic: Boolean,
    val mech: Boolean,
    val gerbers: Boolean,
    val system: Boolean = false,
) {
    fun available(tab: String): Boolean = when (tab) {
        "Board", "3D" -> board
        "Schematic" -> schematic
        "Split" -> board && schematic
        "Mech" -> mech
        "Gerbers" -> gerbers
        "System" -> system
        else -> true
    }
}

data class ViewerRailReply(
    val entries: List<ViewerRailEntry>,
    val has: ViewerRailHas? = null,
    val mode: String = "",
    val host: String = "",
)

/** One tab drawn in the phone viewer's horizontal strip. */
data class ViewerRailTab(
    val id: String,
    val tab: String,
    val label: String,
    val group: String = "",
    val disabled: Boolean,
    val on: Boolean,
    val why: String = "",
    val badge: ViewerRailBadge? = null,
)

/** Gerbers header toggle state derived from the hub's folded `gerbers` (`under == "board"`) entry / `has.gerbers`. */
data class ViewerGerbersToggle(
    val available: Boolean,
    val active: Boolean,
    val visible: Boolean,
)

/** Split layout toggle state derived from the hub's `group == "layout"` (`id == "split"`) rail entry. */
data class ViewerSplitToggle(
    val available: Boolean,
    val active: Boolean,
    val visible: Boolean,
    val why: String = "",
)

enum class ViewerRailStatus { NO_FEATURE, LOADING, LOADED, FAILED }

data class ViewerRailRequest(
    val threadId: String,
    val requestSeq: Int,
    val localSelectionSeq: Int,
)

data class ViewerRailTapOutcome(
    val state: ViewerRailState,
    val tab: String,
    val tabChanged: Boolean,
    val shouldWatch: Boolean,
    val stopWatch: Boolean,
)

data class ViewerRailReconcileOutcome(
    val state: ViewerRailState,
    val tab: String,
    val stopWatch: Boolean,
    val accepted: Boolean,
    val refetch: Boolean = false,
)

/** Pure phone rail state machine: distinguishes no-feature, loading, failure, and authoritative empty replies;
 *  ties replies to (threadId, requestSeq, localSelectionSeq); reconciles active tab against `has` + entries;
 *  orders watch replacement so stopWatch only runs when moving from a watch-owning tab to a non-watch tab. */
data class ViewerRailState(
    val status: ViewerRailStatus = ViewerRailStatus.NO_FEATURE,
    val entries: List<ViewerRailEntry> = emptyList(),
    val has: ViewerRailHas? = null,
    val hasGood: Boolean = false,
    val threadId: String = "",
    val requestSeq: Int = 0,
    val localSelectionSeq: Int = 0,
    val disabledWhy: String = "",
) {
    fun strip(hasRail: Boolean, gerbersSupported: Boolean): List<ViewerRailTab> {
        if (!hasRail) return ViewerRail.fallbackTabs
        return when (status) {
            ViewerRailStatus.NO_FEATURE, ViewerRailStatus.LOADING ->
                if (hasGood) ViewerRail.phoneTabs(entries, gerbersSupported) else emptyList()
            ViewerRailStatus.LOADED -> ViewerRail.phoneTabs(entries, gerbersSupported)
            ViewerRailStatus.FAILED ->
                if (hasGood) ViewerRail.phoneTabs(entries, gerbersSupported) else ViewerRail.fallbackTabs
        }
    }

    fun onFeatureChanged(hasRail: Boolean): ViewerRailState {
        if (!hasRail) {
            return copy(
                status = ViewerRailStatus.NO_FEATURE,
                entries = emptyList(),
                has = null,
                hasGood = false,
                requestSeq = requestSeq + 1,
                disabledWhy = "",
            )
        }
        return if (status == ViewerRailStatus.NO_FEATURE) copy(status = ViewerRailStatus.LOADING) else this
    }

    fun beginRequest(threadId: String, hasRail: Boolean): Pair<ViewerRailState, ViewerRailRequest> {
        val base = if (!hasRail) {
            copy(
                status = ViewerRailStatus.NO_FEATURE,
                entries = emptyList(),
                has = null,
                hasGood = false,
                threadId = threadId,
                disabledWhy = "",
            )
        } else if (threadId != this.threadId) {
            copy(
                status = ViewerRailStatus.LOADING,
                entries = emptyList(),
                has = null,
                hasGood = false,
                threadId = threadId,
                localSelectionSeq = 0,
                disabledWhy = "",
            )
        } else {
            copy(status = if (hasGood) status else ViewerRailStatus.LOADING)
        }
        val nextSeq = base.requestSeq + 1
        val next = base.copy(requestSeq = nextSeq)
        return next to ViewerRailRequest(threadId = threadId, requestSeq = nextSeq, localSelectionSeq = next.localSelectionSeq)
    }

    fun onLocalSelect(): ViewerRailState = copy(localSelectionSeq = localSelectionSeq + 1, disabledWhy = "")

    fun tap(item: ViewerRailTab, currentTab: String): ViewerRailTapOutcome {
        if (item.disabled) {
            return ViewerRailTapOutcome(
                state = copy(disabledWhy = item.why),
                tab = currentTab,
                tabChanged = false,
                shouldWatch = false,
                stopWatch = false,
            )
        }
        val changed = item.tab != currentTab
        val destWatches = ViewerRail.watchesPlot(item.tab)
        return ViewerRailTapOutcome(
            state = onLocalSelect(),
            tab = item.tab,
            tabChanged = changed,
            shouldWatch = changed && destWatches,
            stopWatch = changed && ViewerRail.watchesPlot(currentTab) && !destWatches,
        )
    }

    fun gerbersToggle(hasRail: Boolean, gerbersSupported: Boolean, currentTab: String): ViewerGerbersToggle {
        val active = currentTab == "Gerbers"
        if (!gerbersSupported) return ViewerGerbersToggle(available = false, active = active, visible = active)
        val entry = entries.firstOrNull { it.id == "gerbers" }
        val available = when {
            !hasRail || (status == ViewerRailStatus.FAILED && !hasGood) -> false
            entry != null -> entry.state != "disabled" && (has?.available("Gerbers") ?: true)
            has != null -> has.available("Gerbers")
            else -> false
        }
        val visible = active || (available && currentTab == "Board")
        return ViewerGerbersToggle(available = available, active = active, visible = visible)
    }

    fun toggleGerbers(currentTab: String): ViewerRailTapOutcome {
        val target = if (currentTab == "Gerbers") "Board" else "Gerbers"
        val changed = target != currentTab
        return ViewerRailTapOutcome(
            state = onLocalSelect(),
            tab = target,
            tabChanged = changed,
            shouldWatch = changed && ViewerRail.watchesPlot(target),
            stopWatch = false,
        )
    }

    fun splitToggle(hasRail: Boolean, currentTab: String): ViewerSplitToggle {
        val active = currentTab == "Split"
        val entry = entries.firstOrNull { it.id == "split" }
        val available = when {
            !hasRail || (status == ViewerRailStatus.FAILED && !hasGood) -> true
            entry != null -> entry.state != "disabled" && (has?.available("Split") ?: true)
            has != null -> has.available("Split")
            else -> false
        }
        val visible = active || (available && ViewerRail.isSplitDesignTab(currentTab))
        return ViewerSplitToggle(available = available, active = active, visible = visible, why = entry?.why.orEmpty())
    }

    fun toggleSplit(currentTab: String, lastDesignTab: String): ViewerRailTapOutcome {
        val fallback = if (ViewerRail.isSplitDesignTab(lastDesignTab)) lastDesignTab else "Board"
        val target = if (currentTab == "Split") fallback else "Split"
        val changed = target != currentTab
        return ViewerRailTapOutcome(
            state = onLocalSelect(),
            tab = target,
            tabChanged = changed,
            shouldWatch = changed && ViewerRail.watchesPlot(target),
            stopWatch = false,
        )
    }

    fun onReply(
        token: ViewerRailRequest,
        entries: List<ViewerRailEntry>,
        has: ViewerRailHas? = null,
        hasRail: Boolean,
        gerbersSupported: Boolean,
        currentTab: String,
        hasFileLink: Boolean,
        openedTab: String = "",
    ): ViewerRailReconcileOutcome {
        if (!hasRail || token.threadId != threadId || token.requestSeq != requestSeq) {
            return ViewerRailReconcileOutcome(this, currentTab, stopWatch = false, accepted = false, refetch = false)
        }
        // Drop a reply carrying an older local-selection sequence and request a fresh read instead of reconciling stale page state.
        if (token.localSelectionSeq < localSelectionSeq) {
            return ViewerRailReconcileOutcome(this, currentTab, stopWatch = false, accepted = false, refetch = true)
        }
        val tabs = ViewerRail.phoneTabs(entries, gerbersSupported)
        fun isAvailable(t: ViewerRailTab): Boolean = !t.disabled && (has == null || has.available(t.tab))
        val splitEntry = entries.firstOrNull { it.id == "split" }
        val splitAvailable = if (splitEntry != null) {
            splitEntry.state != "disabled" && (has == null || has.available("Split"))
        } else {
            has != null && has.available("Split")
        }
        val gerbersEntry = entries.firstOrNull { it.id == "gerbers" }
        val gerbersAvailable = gerbersSupported && if (gerbersEntry != null) {
            gerbersEntry.state != "disabled" && (has == null || has.available("Gerbers"))
        } else {
            has != null && has.available("Gerbers")
        }
        val currentEntry = tabs.firstOrNull { it.tab == currentTab }
        // `openedTab`: the tab that shows a file the person opened (from Files, a link or the System page). It holds that file even in a
        // project with no board or part of its own, so a refresh leaves it on show.
        val opened = openedTab.isNotEmpty() && openedTab == currentTab
        val currentValid = opened || when (currentTab) {
            "Split" -> splitAvailable
            "Gerbers" -> gerbersAvailable
            else -> currentEntry != null && isAvailable(currentEntry)
        }
        val hubOnTab = tabs.firstOrNull { it.on && isAvailable(it) }?.tab
            ?: if (splitEntry?.state == "on" && splitAvailable) "Split" else null
            ?: if (gerbersEntry?.state == "on" && gerbersAvailable) "Gerbers" else null
        val nextTab = if (!currentValid) {
            hubOnTab
                ?: tabs.firstOrNull { isAvailable(it) }?.tab
                ?: ""
        } else if (hasFileLink || opened || localSelectionSeq > 0) {
            currentTab
        } else {
            hubOnTab ?: currentTab
        }
        val nextState = copy(
            status = ViewerRailStatus.LOADED,
            entries = entries,
            has = has,
            hasGood = true,
            disabledWhy = if (tabs.any { it.disabled && it.why == disabledWhy }) disabledWhy else "",
        )
        // Ordered watch replacement: only explicitly stop when moving from a watch-owning tab to a non-watch tab.
        val needsStop = nextTab != currentTab && ViewerRail.watchesPlot(currentTab) && !ViewerRail.watchesPlot(nextTab)
        return ViewerRailReconcileOutcome(
            state = nextState,
            tab = nextTab,
            stopWatch = needsStop,
            accepted = true,
            refetch = false,
        )
    }

    fun onFailure(token: ViewerRailRequest, hasRail: Boolean): ViewerRailState {
        if (!hasRail || token.threadId != threadId || token.requestSeq != requestSeq) return this
        return copy(status = ViewerRailStatus.FAILED)
    }
}

/** Injectable transport for crossing reducer reconciliation with ordered watch/stop calls in tests. */
interface ViewerRailTransport {
    fun fetchRail(threadId: String, page: String, diff: Boolean): ViewerRailReply?
    fun watch(threadId: String, kind: String)
    fun stopWatch(threadId: String)
}

/** Coordinates `ViewerRailState` with ordered watch replacement over a `ViewerRailTransport`. */
class ViewerRailController(
    private val transport: ViewerRailTransport,
    var state: ViewerRailState = ViewerRailState(),
    var tab: String = "Files",
) {
    fun selectLocal(nextTab: String) {
        val prev = tab
        state = state.onLocalSelect()
        if (nextTab != prev && ViewerRail.watchesPlot(prev) && !ViewerRail.watchesPlot(nextTab)) {
            transport.stopWatch(state.threadId)
        }
        tab = nextTab
        if (nextTab != prev && ViewerRail.watchesPlot(nextTab)) {
            transport.watch(state.threadId, ViewerRail.idForTab(nextTab))
        }
    }

    fun applyReply(
        token: ViewerRailRequest,
        reply: ViewerRailReply,
        hasRail: Boolean,
        gerbersSupported: Boolean,
        hasFileLink: Boolean = false,
    ): ViewerRailReconcileOutcome {
        val prev = tab
        val out = state.onReply(
            token = token,
            entries = reply.entries,
            has = reply.has,
            hasRail = hasRail,
            gerbersSupported = gerbersSupported,
            currentTab = prev,
            hasFileLink = hasFileLink,
        )
        if (out.refetch) {
            val (nextState, nextReq) = state.beginRequest(state.threadId, hasRail = hasRail)
            state = nextState
            val fresh = transport.fetchRail(state.threadId, ViewerRail.idForTab(tab), tab == "Diff")
            if (fresh != null) {
                return applyReply(nextReq, fresh, hasRail, gerbersSupported, hasFileLink)
            }
            state = state.onFailure(nextReq, hasRail)
            return out
        }
        if (!out.accepted) return out
        state = out.state
        if (out.stopWatch) {
            transport.stopWatch(state.threadId)
        }
        tab = out.tab
        if (out.tab != prev && ViewerRail.watchesPlot(out.tab)) {
            transport.watch(state.threadId, ViewerRail.idForTab(out.tab))
        }
        return out
    }
}

/** Pure phone rail filter, mapping, and active-tab selection (mirrors iOS `ViewerRail.swift`). */
object ViewerRail {
    private val idToTab = mapOf(
        "board" to "Board",
        "schematic" to "Schematic",
        "3d" to "3D",
        "gerbers" to "Gerbers",
        "split" to "Split",
        "mech" to "Mech",
        "system" to "System",
        "files" to "Files",
        "diff" to "Diff",
        "review" to "Review",
        "browser" to "Browser",
    )

    private val tabToId = idToTab.entries.associate { (k, v) -> v to k }

    private val watchTabs = setOf("Board", "Schematic", "3D", "Gerbers", "Split", "Mech")
    private val splitDesignTabs = setOf("Board", "Schematic", "3D")

    const val PROJECT_HOME_PREFIX = "project-home-"
    private val ensuredThreadTabs = setOf("Diff", "Browser", "Terminal")

    fun projectIdFromThreadId(tid: String): String? {
        if (!tid.startsWith(PROJECT_HOME_PREFIX)) return null
        val rest = tid.removePrefix(PROJECT_HOME_PREFIX)
        return rest.ifEmpty { null }
    }

    fun isProjectHome(tid: String): Boolean = projectIdFromThreadId(tid) != null

    /** Tabs that need a real host thread (`viewer.rail {project, ensure: true}`) when the project currently has only `project-home-<id>`. */
    fun needsEnsuredThread(tab: String): Boolean = tab in ensuredThreadTabs

    /** Local projects support `viewer.rail {project}`; linked-machine (`link~id`) and quick chats (`chats`) keep the `card.boards` fallback. */
    fun canUseProjectRail(projectId: String): Boolean =
        projectId.isNotEmpty() && !projectId.contains("~") && projectId != "chats"

    /** Selects `{project: pid}` only when the hub advertises `rail.project` and the id is a local `project-home-<pid>`;
     *  older hubs that advertise `rail` without `rail.project` continue receiving `{thread: "project-home-<pid>"}`. */
    fun railTarget(threadId: String, hasProjectRail: Boolean): ViewerRailTarget {
        if (hasProjectRail) {
            val pid = projectIdFromThreadId(threadId)
            if (pid != null && canUseProjectRail(pid)) return ViewerRailTarget.Project(pid)
        }
        return ViewerRailTarget.Thread(threadId)
    }

    fun fallbackProjectTabs(hasBoards: Boolean): List<ViewerRailTab> {
        val pairs = (if (hasBoards) listOf("board" to "design", "schematic" to "design", "3d" to "design") else emptyList()) + ("files" to "work")
        return pairs.map { (id, group) ->
            val tab = idToTab.getValue(id)
            ViewerRailTab(id = id, tab = tab, label = tab, group = group, disabled = false, on = false)
        }
    }

    fun watchesPlot(tab: String): Boolean = tab in watchTabs
    fun isSplitDesignTab(tab: String): Boolean = tab in splitDesignTabs

    /** Lighting rule: a drawn tab is lit when it is the active tab OR any folded sub-view with `under == item.id` is active (e.g. Gerbers keeps Board lit). */
    fun isTabLit(item: ViewerRailTab, currentTab: String, entries: List<ViewerRailEntry>): Boolean {
        if (item.disabled) return false
        if (item.tab == currentTab) return true
        val currentId = idForTab(currentTab)
        if (entries.any { it.under == item.id && (it.id == currentId || it.state == "on") }) return true
        return item.id == "board" && currentTab == "Gerbers"
    }

    /** Fallback static strip for hubs without feature `rail` (or failed request with no prior good list). */
    val fallbackTabs: List<ViewerRailTab> = listOf(
        "board" to "design", "schematic" to "design", "3d" to "design", "mech" to "design",
        "files" to "work", "diff" to "work", "review" to "work", "browser" to "work",
    ).map { (id, group) ->
        val tab = idToTab.getValue(id)
        ViewerRailTab(id = id, tab = tab, label = tab, group = group, disabled = false, on = false)
    }


    fun idForTab(tab: String): String = tabToId[tab] ?: tab.lowercase()

    fun parseBadge(obj: JSONObject?): ViewerRailBadge? {
        if (obj == null) return null
        val text = obj.optString("text").trim()
        val tone = obj.optString("tone").ifEmpty { "accent" }
        return ViewerRailBadge(text = text, tone = tone)
    }

    fun parse(arr: JSONArray?): List<ViewerRailEntry> {
        if (arr == null) return emptyList()
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            val id = o.optString("id")
            if (id.isEmpty()) return@mapNotNull null
            ViewerRailEntry(
                id = id,
                label = o.optString("label"),
                group = o.optString("group"),
                state = o.optString("state", "off"),
                why = o.optString("why"),
                fold = o.optBoolean("fold", false),
                under = o.optString("under"),
                badge = parseBadge(o.optJSONObject("badge")),
            )
        }
    }

    fun parseHas(obj: JSONObject?): ViewerRailHas? {
        if (obj == null) return null
        return ViewerRailHas(
            board = obj.optBoolean("board", false),
            schematic = obj.optBoolean("schematic", false),
            mech = obj.optBoolean("mech", false),
            gerbers = obj.optBoolean("gerbers", false),
            system = obj.optBoolean("system", false),
        )
    }

    fun parseReply(obj: JSONObject): ViewerRailReply =
        ViewerRailReply(
            entries = parse(obj.optJSONArray("rail")),
            has = parseHas(obj.optJSONObject("has")),
            mode = obj.optString("mode"),
            host = obj.optString("host"),
        )

    /** Filter and map the hub's ordered `viewer.rail` entries to the phone strip.
     *  Preserves hub order, drops `fold == true`, `group == "tools"`, `group == "layout"` (Split lives in the header layout toggle),
     *  and unsupported ids (`simulation`, `gerbers` unless supported).
     *  Does NOT substitute `fallbackTabs` when empty: an authoritative empty reply stays empty. */
    fun phoneTabs(entries: List<ViewerRailEntry>, gerbersSupported: Boolean): List<ViewerRailTab> =
        entries.mapNotNull { e ->
            if (e.fold) return@mapNotNull null
            if (e.group == "tools" || e.group == "layout" || e.id == "split") return@mapNotNull null
            if (e.id == "simulation") return@mapNotNull null
            if (e.id == "gerbers" && !gerbersSupported) return@mapNotNull null
            val tab = idToTab[e.id] ?: return@mapNotNull null
            val disabled = e.state == "disabled"
            ViewerRailTab(
                id = e.id,
                tab = tab,
                label = e.label.ifEmpty { tab },
                group = e.group,
                disabled = disabled,
                on = e.state == "on",
                why = e.why,
                badge = if (disabled) null else e.badge,
            )
        }
}

sealed class ViewerRailTarget {
    data class Project(val projectId: String) : ViewerRailTarget()
    data class Thread(val threadId: String) : ViewerRailTarget()
}

data class ProjectRailRequest(
    val projectId: String,
    val requestSeq: Int,
    val prefer: String,
)

data class ProjectRailTapTarget(
    val threadId: String,
    val tab: String,
    val needsEnsure: Boolean,
)

/** Pure project-page rail state machine: calls `viewer.rail {project, prefer}` with sticky host stability,
 *  exposes hub-ordered tabs + live badges, and resolves tap targets (`host` vs `project-home-<id>` + `ensure: true` for Diff/Browser). */
data class ProjectRailState(
    val status: ViewerRailStatus = ViewerRailStatus.NO_FEATURE,
    val projectId: String = "",
    val host: String = "",
    val entries: List<ViewerRailEntry> = emptyList(),
    val has: ViewerRailHas? = null,
    val hasGood: Boolean = false,
    val requestSeq: Int = 0,
) {
    fun strip(hasRail: Boolean, gerbersSupported: Boolean, hasBoards: Boolean): List<ViewerRailTab> {
        if (!hasRail || !ViewerRail.canUseProjectRail(projectId)) {
            return ViewerRail.fallbackProjectTabs(hasBoards)
        }
        return when (status) {
            ViewerRailStatus.LOADED -> ViewerRail.phoneTabs(entries, gerbersSupported)
            ViewerRailStatus.NO_FEATURE, ViewerRailStatus.LOADING, ViewerRailStatus.FAILED ->
                if (hasGood) ViewerRail.phoneTabs(entries, gerbersSupported)
                else ViewerRail.fallbackProjectTabs(hasBoards)
        }
    }

    fun beginRequest(projectId: String, hasRail: Boolean): Pair<ProjectRailState, ProjectRailRequest> {
        val base = if (!hasRail || !ViewerRail.canUseProjectRail(projectId)) {
            copy(
                status = ViewerRailStatus.NO_FEATURE,
                projectId = projectId,
                host = "",
                entries = emptyList(),
                has = null,
                hasGood = false,
            )
        } else if (projectId != this.projectId) {
            copy(
                status = ViewerRailStatus.LOADING,
                projectId = projectId,
                host = "",
                entries = emptyList(),
                has = null,
                hasGood = false,
            )
        } else {
            copy(status = if (hasGood) status else ViewerRailStatus.LOADING)
        }
        val nextSeq = base.requestSeq + 1
        val next = base.copy(requestSeq = nextSeq)
        return next to ProjectRailRequest(projectId = projectId, requestSeq = nextSeq, prefer = next.host)
    }

    fun onReply(token: ProjectRailRequest, reply: ViewerRailReply, hasRail: Boolean): ProjectRailState {
        if (!hasRail || token.projectId != projectId || token.requestSeq != requestSeq) return this
        return copy(
            status = ViewerRailStatus.LOADED,
            entries = reply.entries,
            has = reply.has,
            hasGood = true,
            host = reply.host.ifEmpty { ViewerRail.PROJECT_HOME_PREFIX + projectId },
        )
    }

    fun onFailure(token: ProjectRailRequest, hasRail: Boolean): ProjectRailState {
        if (!hasRail || token.projectId != projectId || token.requestSeq != requestSeq) return this
        return copy(status = ViewerRailStatus.FAILED)
    }

    fun applyEnsuredHost(newHost: String): ProjectRailState =
        if (newHost.isEmpty()) this else copy(host = newHost)

    fun targetForTap(item: ViewerRailTab): ProjectRailTapTarget? {
        if (item.disabled) return null
        val resolved = host.ifEmpty { ViewerRail.PROJECT_HOME_PREFIX + projectId }
        val needsEnsure = ViewerRail.canUseProjectRail(projectId) &&
            ViewerRail.isProjectHome(resolved) &&
            ViewerRail.needsEnsuredThread(item.tab)
        return ProjectRailTapTarget(threadId = resolved, tab = item.tab, needsEnsure = needsEnsure)
    }
}
