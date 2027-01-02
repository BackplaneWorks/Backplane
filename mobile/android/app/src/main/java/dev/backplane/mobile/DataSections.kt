package dev.backplane.mobile

import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AccountCircle as GlyphUser
import androidx.compose.material.icons.outlined.Archive as GlyphArchive
import androidx.compose.material.icons.outlined.ChatBubbleOutline as GlyphMessage
import androidx.compose.material.icons.outlined.CheckCircle as GlyphCheckCircle
import androidx.compose.material.icons.outlined.DarkMode as GlyphMoon
import androidx.compose.material.icons.outlined.ErrorOutline as GlyphAlert
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Folder as GlyphFolder
import androidx.compose.material.icons.outlined.HighlightOff as GlyphX
import androidx.compose.material.icons.outlined.History as GlyphHistory
import androidx.compose.material.icons.outlined.Layers as GlyphLayers
import androidx.compose.material.icons.outlined.NotificationsNone as GlyphBell
import androidx.compose.material.icons.outlined.PauseCircleOutline as GlyphPause
import androidx.compose.material.icons.outlined.PlayCircleOutline as GlyphPlay
import androidx.compose.material.icons.outlined.PushPin as GlyphPin
import androidx.compose.material.icons.outlined.RadioButtonUnchecked as GlyphCircle
import androidx.compose.material.icons.outlined.Schedule as GlyphClock
import androidx.compose.material.icons.outlined.Sensors as GlyphRadio
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Checklist
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.DeveloperBoard
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

// The sidebar's sections (docs/ALWAYS-ON.md section 8, the hub's present/sections.rs through data/1 `sidebar.sections`):
// Inbox (`needs`, `running`, `snoozed`) and Bench (`pinned`, `active`, `group:*`, `all`, `quiet`).
// The hub decides what is in each; the phone renders them with mobile-native touch ergonomics, explicit icon+word status pills, and swipe actions.

/** One snooze span offered by the hub (`row-snooze` action with `value`, e.g. `<id>|1h`). */
data class DSnoozeOpt(val label: String, val value: String) {
    companion object {
        fun list(a: JSONArray?): List<DSnoozeOpt> = (0 until (a?.length() ?: 0)).mapNotNull { i ->
            a!!.optJSONObject(i)?.let { o ->
                val l = o.optString("label"); val v = o.optString("value")
                if (l.isNotEmpty() && v.isNotEmpty()) DSnoozeOpt(l, v) else null
            }
        }
    }
}

/** One PR or commit reference chip attached to a thread/swarm row (`refs`). */
data class DSecRef(val label: String, val url: String) {
    companion object {
        fun list(a: JSONArray?): List<DSecRef> = (0 until (a?.length() ?: 0)).mapNotNull { i ->
            a!!.optJSONObject(i)?.let { o ->
                val l = o.optString("label"); val u = o.optString("url")
                if (l.isNotEmpty()) DSecRef(l, u) else null
            }
        }
    }
}

/** One hub-supplied action button (section headAction e.g. "Settle 3" / "Undo 5", or due-wait row inline actions "Resume" / "+3 days"). */
data class DSecAction(val label: String, val action: String, val value: String, val hint: String = "", val names: String = "", val icon: String = "") {
    companion object {
        fun of(o: JSONObject?): DSecAction? = o?.let { a ->
            val l = a.optString("label"); val act = a.optString("action")
            if (l.isNotEmpty() && act.isNotEmpty()) DSecAction(l, act, a.optString("value"), a.optString("hint"), a.optString("names"), a.optString("icon")) else null
        }
        fun list(a: JSONArray?): List<DSecAction> = (0 until (a?.length() ?: 0)).mapNotNull { of(a!!.optJSONObject(it)) }
    }
}

/** A folder of a project (the hub's `folders` of a project row): a thread filed in one is in the folder's `threads`, not in the project's. */
data class DSecFolder(val id: String, val title: String, val count: Int, val open: Boolean, val threads: List<DSecRow>) {
    companion object {
        fun list(a: JSONArray?): List<DSecFolder> = (0 until (a?.length() ?: 0)).mapNotNull { a!!.optJSONObject(it) }
            .map { o -> DSecFolder(o.optString("id"), o.optString("title"), o.optInt("count"), o.optBoolean("open"), DSecRow.list(o.optJSONArray("threads"))) }
    }
}

/** A row of a section: a thread, a project (its `key` set) with its visible threads under it, or an agenda item (reminder/task). */
data class DSecRow(val id: String, val title: String, val word: String, val say: String, val want: String, val ago: String, val mark: DMark?, val project: String,
    val off: Boolean, val nav: String, val pinned: Boolean, val key: String, val running: Int, val threads: List<DSecRow>, val css: String, val dots: List<Pair<Boolean, Boolean>>, val kind: String = "", val hide: String = "", val icon: String = "", val menu: List<DMenuItem> = emptyList(),
    /** the fold the hub keeps for a project row (`sidebar.fold.<key>`): the action its chevron sends, folded now, the rows it hides or would hide */
    val fold: String = "", val folded: Boolean = false, val under: Int = 0, val needsCount: Int = 0,
    /** a project's threads with no row under it (finished ones, on its page): counted on its row so none seems lost */
    val rest: Int = 0,
    /** a swarm row's need (present/swarm_need.rs): the line saying what happened and the actions that resolve it; null when nothing waits on the person */
    val need: DNeed? = null,
    /** explicit status pill word & tone from the hub (`badge` in present/sections.rs: bad | run | wait | ok | "") */
    val label: String = "", val tone: String = "",
    /** snooze duration choices (`row-snooze`), wake value (`<id>|off` on snoozed rows), and one-swipe settle id */
    val snooze: List<DSnoozeOpt> = emptyList(), val wake: String = "", val settle: String = "",
    /** hardware indicators for Bench project rows (present/sections.rs `hasBoard`/`hasSchematic`) */
    val hasBoard: Boolean = false, val hasSchematic: Boolean = false,
    /** thread provider id (e.g. claude, codex, antigravity) */
    val provider: String = "",
    /** collapsed-by-default Done (N) fold under a project */
    val doneCount: Int = 0, val doneOpen: Boolean = false, val doneToggle: String = "", val done: List<DSecRow> = emptyList(),
    /** high-signal Inbox fields: concrete detail line, PR/commit refs, check status, next decision, model, swarm counts, agenda schedule/status */
    val detail: String = "", val refs: List<DSecRef> = emptyList(), val checks: String = "", val next: String = "", val model: String = "",
    val members: Int = 0, val working: Int = 0, val whenText: String = "", val status: String = "",
    /** lifecycle fields: unread finished result, due-wait project page & inline actions, project age (>=3d), wait tag/when/over, settleReady */
    val unread: Boolean = false, val page: String = "", val actions: List<DSecAction> = emptyList(),
    val age: String = "", val waitTag: String = "", val waitWhen: String = "", val waitOver: Boolean = false,
    val settleReady: Boolean = false, val settleAction: String = "",
    /** the hub's status glyph (present/sections.rs `glyph`: asks, works, finished, failed, waits), what a finished row did (`tip`), Focus row `projectKey`, and whether it is a project-free chat */
    val glyph: String = "", val tip: String = "", val projectKey: String = "", val chat: Boolean = false,
    /** the project's folders, between its threads and Done */
    val folders: List<DSecFolder> = emptyList(),
    /** a settled thread in a folder: it stays there, dimmed */
    val faded: Boolean = false,
    /** the project's plain rooms, above its threads with its swarms (an older hub sends none and lists them all in Crew) */
    val rooms: List<DataClient.Room> = emptyList()) {
    /** none under a folded project (the hub sends none then) */
    val shownRooms: List<DataClient.Room> get() = if (folded) emptyList() else rooms
    /** none under a folded project (the hub sends none then) */
    val shownFolders: List<DSecFolder> get() = if (folded) emptyList() else folders
    companion object {
        fun of(o: JSONObject): DSecRow = DSecRow(o.optString("id"), o.optString("title"), o.optString("word"), o.optString("say"), o.optString("want"), o.optString("ago"),
            parseMark(o.optJSONObject("mark")), o.optString("project"), o.optBoolean("off"), o.optString("nav"), o.optBoolean("pinned"), o.optString("key"), o.optInt("running"),
            list(o.optJSONArray("threads")), o.optString("css"), (0 until (o.optJSONArray("dots")?.length() ?: 0)).map { i -> o.getJSONArray("dots").getJSONObject(i).let { it.optBoolean("here") to it.optBoolean("dim") } }, o.optString("kind"), o.optString("hide"), o.optString("icon"), DMenuItem.list(o.optJSONArray("menu")),
            o.optString("fold"), o.optBoolean("folded"), o.optInt("under"), o.optInt("needsCount"), o.optInt("rest"), DNeed.of(o.optJSONObject("need")),
            o.optString("label"), o.optString("tone"), DSnoozeOpt.list(o.optJSONArray("snooze")), o.optString("wake"), o.optString("settle"),
            o.optBoolean("hasBoard"), o.optBoolean("hasSchematic"), o.optString("provider"),
            o.optInt("doneCount"), o.optBoolean("doneOpen"), o.optString("doneToggle"), list(o.optJSONArray("done")),
            o.optString("detail"), DSecRef.list(o.optJSONArray("refs")), o.optString("checks"), o.optString("next"), o.optString("model"),
            o.optInt("members"), o.optInt("working"), o.optString("when"), o.optString("status"),
            o.optBoolean("unread"), o.optString("page"), DSecAction.list(o.optJSONArray("actions")),
            o.optString("age"), o.optString("waitTag"), o.optString("waitWhen"), o.optBoolean("waitOver"),
            o.optBoolean("settleReady"), o.optString("settleAction"), o.optString("glyph"), o.optString("tip"), o.optString("projectKey"), o.optBoolean("chat"),
            DSecFolder.list(o.optJSONArray("folders")), o.optBoolean("faded"), DataClient.Room.list(o.optJSONArray("rooms")))
        fun list(a: JSONArray?): List<DSecRow> = (0 until (a?.length() ?: 0)).map { of(a!!.getJSONObject(it)) }
    }
    /** a chevron on the row: something is under it, or it is folded (an older hub sends no fold) */
    val canFold: Boolean get() = fold.isNotEmpty() && (folded || under > 0)
    /** a live swarm's row (`kind` swarm): it opens the swarm's page, its room */
    val swarmRoom: String? get() = if (kind == "swarm") nav.removePrefix("@room:").takeIf { it.isNotEmpty() && nav.startsWith("@room:") } else null
}

/** Explicit, glanceable icon+word status pill resolved from hub `label`+`tone` (or legacy `word`+`want`). Pure, unit-tested. */
enum class PillKind { APPROVE, INPUT, SIGN_IN, FAILED, STOPPED, WORKING, WAITING, DONE, SNOOZED }
enum class PillTone { BAD, BAD_OUTLINE, RUN, WAIT, OK, DIM }
data class StatusPillModel(val kind: PillKind, val label: String, val tone: PillTone)

/** Resolve the status pill for a thread/swarm row; returns null when idle with nothing to say.
 *  Snoozed rows keep their real status (Failed/Working/Done…) since the section header already says Snoozed and line 2 shows "Wakes in …". */
fun statusPillOf(r: DSecRow): StatusPillModel? {
    val rawLabel = r.label.trim()
    val rawTone = r.tone.trim()
    if (rawLabel.isNotEmpty()) {
        val kind = when (rawLabel.lowercase()) {
            "approve" -> PillKind.APPROVE
            "sign in" -> PillKind.SIGN_IN
            "input" -> PillKind.INPUT
            "failed" -> PillKind.FAILED
            "stopped" -> PillKind.STOPPED
            "working" -> PillKind.WORKING
            "waiting", "background", "limit", "fab", "parts", "print", "review", "bench", "other" -> PillKind.WAITING
            "done" -> PillKind.DONE
            else -> when (rawTone) {
                "bad" -> PillKind.INPUT
                "run" -> PillKind.WORKING
                "wait" -> PillKind.WAITING
                "ok" -> PillKind.DONE
                else -> PillKind.SNOOZED
            }
        }
        val tone = when {
            kind == PillKind.FAILED || kind == PillKind.STOPPED -> PillTone.BAD_OUTLINE
            rawTone == "bad" -> PillTone.BAD
            rawTone == "run" -> PillTone.RUN
            rawTone == "wait" -> PillTone.WAIT
            rawTone == "ok" -> PillTone.OK
            else -> PillTone.DIM
        }
        return StatusPillModel(kind, rawLabel, tone)
    }
    val derived = when (r.word) {
        "needs" -> when (r.want) {
            "approval" -> StatusPillModel(PillKind.APPROVE, "Approve", PillTone.BAD)
            "sign-in" -> StatusPillModel(PillKind.SIGN_IN, "Sign in", PillTone.BAD)
            else -> StatusPillModel(PillKind.INPUT, "Input", PillTone.BAD)
        }
        "failed" -> StatusPillModel(PillKind.FAILED, "Failed", PillTone.BAD_OUTLINE)
        "cut", "interrupted" -> StatusPillModel(PillKind.STOPPED, "Stopped", PillTone.BAD_OUTLINE)
        "running" -> StatusPillModel(PillKind.WORKING, "Working", PillTone.RUN)
        "monitoring" -> StatusPillModel(PillKind.WAITING, "Background", PillTone.WAIT)
        "limit" -> StatusPillModel(PillKind.WAITING, "Limit", PillTone.WAIT)
        "done" -> StatusPillModel(PillKind.DONE, "Done", PillTone.OK)
        else -> null
    }
    return derived ?: if (r.wake.isNotEmpty()) StatusPillModel(PillKind.SNOOZED, "Snoozed", PillTone.DIM) else null
}

/** Partition the hub's sections into the mobile-native Inbox and Bench tabs. Pure, unit-tested. */
data class MobilePartition(
    val inbox: List<DSection>,
    val bench: List<DSection>,
    val needsCount: Int,
    val runningCount: Int,
    val snoozedCount: Int,
    /** What the hub asks beside its sections (the second-machine prompt): drawn in Needs you and counted in [needsCount]. */
    val asked: Int = 0,
) {
    val inboxEmpty: Boolean get() = needsCount == 0 && runningCount == 0
    /** The Focus pane's count: the hub's own (its sections' rows) and what it asks beside them; with no count from the hub, what needs the person. */
    fun focusBadge(hubCount: Int?): Int = hubCount?.plus(asked) ?: needsCount
    /** Top projects, with pinned projects ahead of recent ones. */
    fun quickJumpProjects(limit: Int = 3): List<DSecRow> {
        val seen = HashSet<String>()
        val out = ArrayList<DSecRow>(limit)
        for (id in listOf("pinned", "active")) {
            val sec = bench.firstOrNull { it.id == id } ?: continue
            for (r in sec.rows) {
                if (r.key.isNotEmpty() && seen.add(r.key)) {
                    out.add(r)
                    if (out.size >= limit) return out
                }
            }
        }
        return out
    }
}

/** The Focus (Inbox) tab's sections when an older hub sends no `tab`. */
private val INBOX_IDS = setOf("needs", "running", "recent", "agenda", "chats", "snoozed", "waiting", "stale")
/** What stays under Focus's All clear row: nothing waits or runs, but recent completions, reminders/tasks, chats, waiting/snoozed and Idle stay reachable. */
fun quietInbox(inbox: List<DSection>): List<DSection> = inbox.filter { it.id == "recent" || it.id == "agenda" || it.id == "chats" || it.id == "snoozed" || it.id == "waiting" || it.id == "stale" || it.kind == "note" }

/** [asked]: items the hub asks beside its sections (the second-machine prompt, when it is drawn): Needs you holds them too. */
fun partitionSections(sections: List<DSection>, asked: Int = 0): MobilePartition {
    val inbox = sections.filter {
        when (it.tab) {
            "focus" -> true
            "projects", "crew" -> false
            else -> it.id in INBOX_IDS || it.kind == "agenda" || it.kind == "waiting" || it.kind == "note"
        }
    }
    val bench = sections.filter {
        val inProjects = when (it.tab) {
            "projects" -> true
            "focus", "crew" -> false
            else -> it.kind == "projects"
        }
        inProjects && !(it.id == "active" && it.rows.isEmpty() && !(it.fold && it.count > 0))
    }
    val needs = (sections.firstOrNull { it.id == "needs" }?.let { maxOf(it.count, it.rows.size) } ?: 0) + asked
    val running = sections.firstOrNull { it.id == "running" }?.let { maxOf(it.count, it.rows.size) } ?: 0
    val snoozed = sections.firstOrNull { it.id == "waiting" || it.id == "snoozed" }?.let { maxOf(it.count, it.rows.size) } ?: 0
    return MobilePartition(inbox, bench, needs, running, snoozed, asked)
}

/** Gentle "needs you" cat hop: ~2.5 dp soft upward bounce over the first 45% of a calm 1.6 s cycle, resting quietly the rest of the cycle. */
const val CREW_BOUNCE_CYCLE_MS = 1600f
const val CREW_BOUNCE_HOP_FRAC = 0.45f
const val CREW_BOUNCE_AMPLITUDE_DP = 2.5f
fun crewBounceOffsetDp(elapsedMs: Float): Float {
    val mod = ((elapsedMs % CREW_BOUNCE_CYCLE_MS) + CREW_BOUNCE_CYCLE_MS) % CREW_BOUNCE_CYCLE_MS
    val phase = mod / CREW_BOUNCE_CYCLE_MS
    if (phase >= CREW_BOUNCE_HOP_FRAC) return 0f
    return (-CREW_BOUNCE_AMPLITUDE_DP * kotlin.math.sin(Math.PI * (phase / CREW_BOUNCE_HOP_FRAC))).toFloat()
}

/** The faces the top bar's crew pill shows beside Bub, from the other bots' moods in the hub's order: whoever asks ("wait", "error") first, then
 *  whoever works ("work", "talk"), then the rest, at most [max]; how many are left for "+n"; and whether a bot left out asks.
 *  Matches the desktop's crewbar.rs `top_plan`, the web's `crewTopPlan` and iOS's `Home.crewTopPlan`. */
data class CrewTopPlan(val faces: List<Int>, val more: Int, val hiddenAsks: Boolean)
fun crewTopPlan(moods: List<String>, max: Int): CrewTopPlan {
    fun rank(m: String) = if (m == "wait" || m == "error") 0 else if (m == "work" || m == "talk") 1 else 2
    val order = moods.indices.sortedWith(compareBy({ rank(moods[it]) }, { it }))
    return CrewTopPlan(order.take(max), (moods.size - max).coerceAtLeast(0), order.drop(max).any { rank(moods[it]) == 0 })
}

/** Whether a bot needs the user's attention (open question/approval, failure, or listed in the hub's `needs` section). */
fun botNeedsAttention(
    threadId: String,
    threadState: String?,
    waiting: Int,
    threadStatus: String = "",
    needsRowIds: Set<String> = emptySet(),
): Boolean {
    if (threadId.isNotEmpty() && threadId in needsRowIds) return true
    if (waiting > 0) return true
    if (threadState == "asking" || threadState == "needs" || threadState == "failed") return true
    if (threadStatus == "blocked" || threadStatus == "failed") return true
    return false
}

data class BotStatusLine(val word: String, val tone: String)

/** Live status line and tone ("bad" | "run" | "dim") for a bot in the Crew dock or Crew tab. */
fun botStatusLine(
    note: String,
    threadId: String,
    threadState: String?,
    waiting: Int,
    threadStatus: String = "",
    needsRowIds: Set<String> = emptySet(),
    uber: Boolean,
): BotStatusLine {
    if ((threadId.isNotEmpty() && threadId in needsRowIds) || waiting > 0 || threadState == "asking" || threadState == "needs" || threadStatus == "blocked") {
        return BotStatusLine("needs you", "bad")
    }
    if (threadState == "failed" || threadStatus == "failed") return BotStatusLine("failed", "bad")
    if (threadState == "working" || threadStatus == "active") return BotStatusLine("working", "run")
    val trimmed = note.trim()
    if (trimmed.isNotEmpty()) return BotStatusLine(trimmed, "dim")
    return BotStatusLine(if (uber) "uberbot" else "bot", "dim")
}

/** Target project breadcrumb `(key, title)` for a thread or swarm header; null when sections are unavailable, the item is a chat/scratch/history/unbound thread, or no project with a key matches. */
data class ProjectBreadcrumbTarget(val key: String, val title: String) {
    fun toSecRow(): DSecRow = DSecRow(
        id = "", title = title, word = "", say = "", want = "", ago = "", mark = null,
        project = title, off = false, nav = key, pinned = false, key = key, running = 0,
        threads = emptyList(), css = "", dots = emptyList(),
    )
}

fun projectBreadcrumbTarget(
    projectId: String,
    history: Boolean = false,
    projects: List<DProject>,
    sections: List<DSection> = emptyList(),
    hasSections: Boolean,
): ProjectBreadcrumbTarget? {
    if (!hasSections || history) return null
    val raw = projectId.substringAfterLast('|')
    if (raw.isEmpty() || raw == "chats" || raw == "scratch") return null
    val proj = projects.firstOrNull { it.id == projectId || it.id.substringAfterLast('|') == raw }
    val secRows = sections.filter { it.kind == "projects" }.flatMap { it.rows }
    val sec = secRows.firstOrNull { r ->
        r.id == projectId || r.id.substringAfterLast('|') == raw || (proj != null && proj.key.isNotEmpty() && (r.key == proj.key || r.nav == proj.key))
    }
    val key = proj?.key?.takeIf { it.isNotEmpty() } ?: sec?.key?.takeIf { it.isNotEmpty() } ?: sec?.nav?.takeIf { it.isNotEmpty() } ?: ""
    val title = proj?.title?.takeIf { it.isNotEmpty() } ?: sec?.title?.takeIf { it.isNotEmpty() } ?: ""
    if (key.isEmpty() || title.isEmpty()) return null
    return ProjectBreadcrumbTarget(key, title)
}

/** One button of a swarm's need: `act` says what a press does (NeedUi.press), `room` and `thread` are the hub's ids (a far hub's with its prefix). */
data class DNeedAct(val label: String, val act: String, val room: String, val thread: String)
data class DNeed(val line: String, val why: String, val actions: List<DNeedAct>) {
    companion object {
        fun of(o: JSONObject?): DNeed? = o?.let { n -> DNeed(n.optString("line"), n.optString("why"), (0 until (n.optJSONArray("actions")?.length() ?: 0)).mapNotNull { n.getJSONArray("actions").optJSONObject(it) }
            .map { DNeedAct(it.optString("label"), it.optString("act"), it.optString("room"), it.optString("thread")) }).takeIf { it.line.isNotEmpty() || it.actions.isNotEmpty() } }
    }
}
/** What a press of a need's button does: open the swarm's page (as a tap on its row), open a thread or an account's sign-in, or ask the hub (`swarm.act`). */
sealed interface NeedGo {
    object Board : NeedGo
    data class Thread(val id: String) : NeedGo
    data class Account(val id: String) : NeedGo
    data class Call(val method: String, val params: JSONObject) : NeedGo
}
/** The need's presses, pure (SwarmNeedTest). */
object NeedUi {
    private val asks = setOf("resume", "raise", "retry", "move", "signin")
    fun press(a: DNeedAct): NeedGo? = when {
        a.act == "board" -> NeedGo.Board
        a.act == "open" -> a.thread.takeIf { it.isNotEmpty() }?.let { NeedGo.Thread(it) }
        a.act in asks -> NeedGo.Call("swarm.act", JSONObject().put("room", a.room).put("action", a.act).also { if (a.thread.isNotEmpty()) it.put("thread", a.thread) })
        else -> null
    }
    /** what `swarm.act`'s reply opens next: `open` "account:<id>" (that account's sign-in) or "thread:<id>" (the terminal of a provider's sign-in is on it) */
    fun after(reply: JSONObject?): NeedGo? { val o = reply?.optString("open").orEmpty()
        return when { o.startsWith("account:") -> NeedGo.Account(o.removePrefix("account:")); o.startsWith("thread:") -> NeedGo.Thread(o.removePrefix("thread:")); else -> null }.takeIf { o.substringAfter(':').isNotEmpty() } }
}

/** An item of a project row's menu, the hub's (present/sections.rs `project_menu`): `id` says what it does here, `sub` is Move to group's list. */
data class DMenuItem(val id: String, val label: String, val action: String, val value: String, val confirm: Boolean, val sub: List<DMenuItem>) {
    companion object {
        fun list(a: JSONArray?): List<DMenuItem> = (0 until (a?.length() ?: 0)).map { i -> a!!.getJSONObject(i).let { o ->
            DMenuItem(o.optString("id"), o.optString("label"), o.optString("action"), o.optString("value"), o.optBoolean("confirm"), list(o.optJSONArray("sub"))) } }
        /** A chat's Move to project… (`id` "move") or thread's Move to machine… (`id` "move_machine"): its `sub` sends `sidebar.act`. */
        const val MOVE_PROJECT = "row-move-project"
        /** Move to folder… (`id` "file"): its `sub` is the project's folders (each a `thread-file`), then New folder… ([NEW_FOLDER]), which asks its name here. */
        private val lists = setOf("move", "move_machine", "file")
        fun isMove(m: DMenuItem) = m.id in lists && m.sub.isNotEmpty()
        /** A thread row's menu: the hub's items that have words; Move to project… / machine… / folder… only while there is a target. */
        fun thread(menu: List<DMenuItem>): List<DMenuItem> = menu.filter { it.label.isNotEmpty() && (it.id !in lists || it.sub.isNotEmpty()) }
        const val THREAD_FILE = "thread-file"
        const val FOLDER_NEW = "folder-new"
        const val NEW_FOLDER = "new-folder"
        /** Remove from folder: a `sidebar.act` like the folders of the list, not a `thread.act`. */
        fun isUnfile(m: DMenuItem) = m.id == "unfile" && m.action == THREAD_FILE && m.value.isNotEmpty()
        /** What `sidebar.act` `folder-new` takes: New folder…'s value is "<project>" or "<project>\u001f<thread>", and the name goes between. Null without a name. */
        fun folderNamed(value: String, name: String): String? {
            val n = name.replace("\u001f", "").trim(); val project = value.substringBefore('\u001f'); val thread = value.substringAfter('\u001f', "")
            if (n.isEmpty() || project.isEmpty()) return null
            return listOf(project, n, thread).filter { it.isNotEmpty() }.joinToString("\u001f")
        }
        /** What a phone's long press lists: the hub's menu without Open folder (the folder is on the hub's machine) and New swarm when swarms are off. */
        fun phone(menu: List<DMenuItem>, swarms: Boolean): List<DMenuItem> = menu.filter { it.id != "open" && (swarms || it.id != "swarm") && it.label.isNotEmpty() }
    }
}
/** One stacked sidebar pane supplied by the hub (`tabs` in `sidebar.sections` / `shell.sync`): Crew, Focus, Projects. */
data class DSideTab(val id: String, val title: String, val count: Int = 0, val tone: String = "", val open: Boolean = true, val size: Int = if (id == "crew") 20 else 40) {
    companion object {
        fun list(a: JSONArray?): List<DSideTab> = (0 until (a?.length() ?: 0)).mapNotNull { i ->
            a!!.optJSONObject(i)?.let { o ->
                val id = o.optString("id")
                val defSize = if (id == "crew") 20 else 40
                if (id.isNotEmpty()) DSideTab(id, o.optString("title"), o.optInt("count"), o.optString("tone"), o.optBoolean("open", true), o.optInt("size", defSize)) else null
            }
        }
    }
}
data class DSection(val id: String, val kind: String, val title: String, val count: Int, val fold: Boolean, val open: Boolean, val toggle: String, val group: String, val rename: Boolean, val rows: List<DSecRow>, val hint: String = "", val summary: String = "", val summaryTone: String = "", val headAction: DSecAction? = null, val more: Int = 0, val tab: String = "", val glyph: String = "") {
    companion object {
        fun list(a: JSONArray?): List<DSection> = (0 until (a?.length() ?: 0)).map { i -> a!!.getJSONObject(i).let { o ->
            DSection(o.optString("id"), o.optString("kind"), o.optString("title"), o.optInt("count"), o.optBoolean("fold"), o.optBoolean("open"), o.optString("toggle"), o.optString("group"), o.optBoolean("rename"), DSecRow.list(o.optJSONArray("rows")), o.optString("hint"), o.optString("summary"), o.optString("summaryTone"), DSecAction.of(o.optJSONObject("headAction")), o.optInt("more"), o.optString("tab"), o.optString("glyph")) } }
        /** The Needs-you head as the hub sends it (its id, kind and glyph), for an item the hub hands beside its sections while it has no row there. */
        fun needsHead(title: String, count: Int): DSection = list(JSONArray().put(JSONObject().put("id", "needs").put("kind", "threads").put("title", title).put("count", count).put("open", true).put("glyph", "circle-alert"))).first()
        fun groups(a: JSONArray?): List<Pair<String, String>> = (0 until (a?.length() ?: 0)).map { i -> a!!.getJSONObject(i).let { it.optString("value") to it.optString("label") } }
    }
}

/** The hub's glyph names (present/sections.rs `glyph`, `section_glyph`) as Material icons; an unknown one is the circle. */
fun glyphIcon(name: String): ImageVector = when (name) {
    "circle-alert" -> Icons.Outlined.GlyphAlert; "circle-x" -> Icons.Outlined.GlyphX; "circle-pause" -> Icons.Outlined.GlyphPause; "circle-play" -> Icons.Outlined.GlyphPlay
    "circle-check" -> Icons.Outlined.GlyphCheckCircle; "user" -> Icons.Outlined.GlyphUser; "message-square" -> Icons.Outlined.GlyphMessage; "radio" -> Icons.Outlined.GlyphRadio
    "clock" -> Icons.Outlined.GlyphClock; "layers" -> Icons.Outlined.GlyphLayers; "bell" -> Icons.Outlined.GlyphBell; "archive" -> Icons.Outlined.GlyphArchive
    "pin" -> Icons.Outlined.GlyphPin; "history" -> Icons.Outlined.GlyphHistory; "moon" -> Icons.Outlined.GlyphMoon; "folder" -> Icons.Outlined.GlyphFolder
    else -> Icons.Outlined.GlyphCircle
}
/** A head's glyph tone by its list (as the desktop's `head_token`): what asks, works, waits, finished. */
fun headGlyphTone(id: String): String = when (id) { "needs" -> "bad"; "running" -> "run"; "waiting" -> "wait"; "recent" -> "ok"; else -> "" }
@Composable
fun glyphColor(tone: String): androidx.compose.ui.graphics.Color = when (tone) { "bad" -> dcs.error; "run" -> dcs.primary; "wait" -> dwarn; "ok" -> dok; else -> dcs.onSurfaceVariant }

/** Leading semantic dot + plain coloured status word (no bordered pill box). */
@Composable
fun StatusPill(pill: StatusPillModel, modifier: Modifier = Modifier, dot: Boolean = true) {
    val fg = when (pill.tone) {
        PillTone.BAD, PillTone.BAD_OUTLINE -> dcs.error
        PillTone.RUN -> dcs.primary
        PillTone.WAIT -> dwarn
        PillTone.OK -> dok
        PillTone.DIM -> dcs.onSurfaceVariant
    }
    Row(
        modifier.testTag("pill.${pill.kind.name.lowercase()}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        if (dot) Box(Modifier.size(6.dp).background(fg, CircleShape))
        Text(streamed(Tr.t(pill.label)), color = fg, fontFamily = BpUi, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
    }
}

@Composable
fun SectionHead(s: DSection, onLong: (() -> Unit)?) {
    @OptIn(ExperimentalFoundationApi::class)
    Column(Modifier.fillMaxWidth().combinedClickable(onClick = { if (s.fold) DataClient.toggleSection(s.toggle) }, onLongClick = onLong).padding(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 4.dp).testTag("home.section.${s.id}")) {
        Row(Modifier.fillMaxWidth().heightIn(min = 28.dp), verticalAlignment = Alignment.CenterVertically) {
            if (s.glyph.isNotEmpty()) { Icon(glyphIcon(s.glyph), null, tint = glyphColor(headGlyphTone(s.id)), modifier = Modifier.size(14.dp).testTag("home.section.glyph.${s.id}")); Spacer(Modifier.width(8.dp)) }
            DMono(SidebarText.section(s.title, s.id).uppercase(), if (s.id == "needs") dcs.error else dcs.onSurfaceVariant, 11, bold = s.id == "needs")
            if (s.fold || s.kind == "threads" || s.kind == "agenda" || s.kind == "waiting") { Spacer(Modifier.width(6.dp)); DMono("${s.count}", dfaint, 11) }
            if (s.summary.isNotEmpty()) {
                Spacer(Modifier.width(6.dp))
                val sColor = when (s.summaryTone) { "wait" -> dwarn; "ok" -> dok; else -> dfaint }
                Text(
                    streamed("· " + s.summary.split(" · ").joinToString(" · ") { Tr.t(it) }),
                    color = sColor,
                    fontFamily = BpMono,
                    fontSize = 11.sp,
                    maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            } else {
                Spacer(Modifier.weight(1f))
            }
            s.headAction?.let { act ->
                Box(
                    Modifier
                        .heightIn(min = 32.dp)
                        .clickable { DataClient.rowAct(act.action, act.value) }
                        .padding(horizontal = 4.dp, vertical = 4.dp)
                        .testTag("home.section.headact.${s.id}"),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(streamed(Tr.t(act.label)), color = dcs.primary, fontFamily = BpUi, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
                }
            }
            if (s.fold) {
                Spacer(Modifier.width(4.dp))
                Icon(if (s.open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp))
            }
        }
        if (s.hint.isNotEmpty() && s.open) DMono(Tr.t(s.hint), dfaint, 10, Modifier.padding(top = 2.dp))
    }
}

/** Inline note section (e.g. `stale` / Idle): names idle projects + borderless 1-tap Settle button right in Focus. */
@Composable
fun NoteSectionRow(s: DSection) {
    Column(Modifier.fillMaxWidth().testTag("home.section.${s.id}")) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 44.dp).padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            DMono(Tr.t(s.title).uppercase(), dcs.onSurfaceVariant, 11)
            if (s.count > 0) DMono("${s.count}", dfaint, 11)
            if (s.summary.isNotEmpty()) {
                Text(
                    streamed("· " + s.summary),
                    color = dcs.onSurfaceVariant,
                    fontFamily = BpUi,
                    fontSize = 12.sp,
                    maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
            } else {
                Spacer(Modifier.weight(1f))
            }
            s.headAction?.let { act ->
                Box(
                    Modifier
                        .heightIn(min = 36.dp)
                        .clickable { DataClient.rowAct(act.action, act.value) }
                        .padding(horizontal = 4.dp, vertical = 4.dp)
                        .testTag("home.section.headact.${s.id}"),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(streamed(Tr.t(act.label)), color = dcs.primary, fontFamily = BpUi, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
                }
            }
        }
    }
}

/** A mobile-native thread row (min 56dp): two-line title + project/meta subtitle, explicit right-aligned StatusPill,
 *  and native Material 3 swipe actions (trailing swipe = Snooze sheet, leading swipe = Settle or Wake). */
@OptIn(ExperimentalFoundationApi::class, ExperimentalMaterial3Api::class)
@Composable
fun SectionThread(r: DSecRow, indent: Int = 12, showProject: Boolean = false, faded: Boolean = false, sectionId: String = "", owned: Boolean = false, openThread: (String) -> Unit = {}, onOpenProject: (() -> Unit)? = null, open: (String) -> Unit) {
    val atRest = owned && r.word == "done"
    var menu by remember { mutableStateOf(false) }
    var snoozeSheet by remember { mutableStateOf(false) }
    var moveSheet by remember { mutableStateOf<DMenuItem?>(null) }
    val acts = if (r.key.isEmpty() && r.swarmRoom == null) DMenuItem.thread(r.menu) else emptyList()
    val need = r.need?.takeIf { r.kind == "swarm" }
    val pill = remember(r.label, r.tone, r.word, r.want, r.wake, sectionId, atRest) {
        if (atRest) null else if (r.wake.isNotEmpty()) StatusPillModel(PillKind.SNOOZED, "Snoozed", PillTone.DIM)
        else {
            val base = statusPillOf(r)
            if (base != null && sectionId == "running") base.copy(tone = PillTone.RUN) else base
        }
    }
    val canSwipeStart = r.wake.isNotEmpty() || r.settle.isNotEmpty()
    val canSwipeEnd = r.snooze.isNotEmpty()
    val hasMenu = r.hide.isNotEmpty() || acts.isNotEmpty() || canSwipeEnd || r.wake.isNotEmpty()

    val uriHandler = LocalUriHandler.current
    val timeText = if (atRest) "" else if (r.ago.isNotEmpty()) (if (r.wake.isNotEmpty()) Msg.mobile_snooze_wakes(r.ago) else r.ago) else ""
    val showProjLink = showProject && r.kind != "wait" && r.project.isNotEmpty() && onOpenProject != null
    val meta = buildList {
        if (r.kind == "wait") {
            if (r.detail.isNotEmpty()) add(r.detail)
        } else {
            if (showProject && r.project.isNotEmpty() && !showProjLink) add(r.project)
            if (r.kind == "swarm" && r.members > 0) add(if (r.working > 0) "${r.working}/${r.members}" else "${r.members}")
        }
        r.mark?.let { add(it.short + if (it.away) " · " + Msg.android_away else "") }
    }.joinToString(" · ")

    val rowContent: @Composable () -> Unit = {
        Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant)) {
            Box {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .alpha(if (r.off || faded) .55f else 1f)
                        .combinedClickable(
                            onClick = { if (!r.off) open(if (r.kind == "wait" && r.page.isNotEmpty()) r.page else r.nav) },
                            onLongClick = if (hasMenu) ({ menu = true }) else null,
                        )
                        .padding(start = indent.dp, end = 12.dp, top = if (owned) 10.dp else 7.dp, bottom = if (showProjLink) 4.dp else if (owned) 10.dp else 7.dp)
                        .testTag("home.section.thread.${r.id}"),
                    verticalAlignment = if (owned) Alignment.Top else Alignment.CenterVertically,
                ) {
                    // On Focus rows, the project's larger badge (or chat icon for Chats) leads; elsewhere, the status glyph leads.
                    val hasProjBadge = r.icon.isNotEmpty() || r.css.isNotEmpty()
                    val hasChatBadge = !hasProjBadge && r.chat && showProject
                    val glyph = r.glyph.ifEmpty { if (r.wake.isNotEmpty() || r.kind == "wait") "clock" else "" }
                    val hasLeadingMark = hasProjBadge || hasChatBadge || owned || glyph.isNotEmpty()
                    if (hasProjBadge) {
                        if (r.icon == "backplane") androidx.compose.foundation.Image(androidx.compose.ui.res.painterResource(if (dcs.background.luminance() > 0.5f) R.drawable.brand_light else R.drawable.brand_dark), r.project.ifEmpty { null }, Modifier.size(20.dp).testTag("home.section.badge.${r.id}"))
                        else Icon(badgeGlyph(r.icon), r.project.ifEmpty { null }, tint = runCatching { Color(android.graphics.Color.parseColor(r.css)) }.getOrDefault(dok), modifier = Modifier.size(20.dp).testTag("home.section.badge.${r.id}"))
                        Spacer(Modifier.width(10.dp))
                    } else if (hasChatBadge) {
                        Icon(Icons.Outlined.GlyphMessage, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp).testTag("home.section.badge.${r.id}"))
                        Spacer(Modifier.width(10.dp))
                    } else if (glyph.isNotEmpty()) {
                        val tone = if (r.kind == "wait") "wait" else if (r.wake.isNotEmpty()) "" else if (sectionId == "running") "run" else r.tone
                        Icon(glyphIcon(glyph), r.tip.ifEmpty { null }, tint = glyphColor(tone), modifier = Modifier.padding(top = if (owned) 3.dp else 0.dp).size(16.dp).testTag("home.section.glyph.${r.id}"))
                        Spacer(Modifier.width(10.dp))
                    } else if (owned) {
                        Box(Modifier.padding(top = 3.dp, end = 10.dp).size(16.dp), contentAlignment = Alignment.Center) { if (atRest) Box(Modifier.size(6.dp).background(dok, CircleShape)) }
                    }
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        // Line 1: title flush at gutter + right-aligned muted age
                        Row(verticalAlignment = Alignment.Top) {
                            if (r.unread && !hasLeadingMark) {
                                Box(Modifier.padding(top = 6.dp, end = 6.dp).size(6.dp).background(dok, CircleShape))
                            }
                            Text(
                                streamed(r.title),
                                color = dcs.onSurface,
                                fontFamily = BpUi,
                                fontSize = 15.sp,
                                fontWeight = if (r.word == "needs" || r.unread) FontWeight.Bold else FontWeight.Medium,
                                maxLines = 2,
                                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            if (r.pinned) {
                                Spacer(Modifier.width(6.dp))
                                Icon(Icons.Default.PushPin, Msg.tools_pinned, tint = dcs.primary, modifier = Modifier.padding(top = 4.dp).size(12.dp).testTag("home.section.pinned.${r.id}"))
                            }
                            if (timeText.isNotEmpty()) {
                                Spacer(Modifier.width(8.dp))
                                DMono(timeText, dfaint, 11, Modifier.padding(top = 3.dp))
                            }
                        }
                        // Line 2: plain coloured status word + clickable project link + muted metadata + due-wait actions
                        if ((pill != null && need == null) || showProjLink || meta.isNotEmpty() || (r.kind == "wait" && r.actions.isNotEmpty())) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                                if (pill != null && need == null) StatusPill(pill, dot = !hasLeadingMark)
                                if (showProjLink && onOpenProject != null) {
                                    if (pill != null && need == null) Text("·", color = dfaint, fontFamily = BpUi, fontSize = 12.sp)
                                    Box(
                                        Modifier
                                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                                            .clickable { onOpenProject() }
                                            .testTag("home.section.projlink.${r.id}"),
                                        contentAlignment = Alignment.CenterStart,
                                    ) {
                                        Text(
                                            streamed(r.project),
                                            color = dcs.primary,
                                            fontFamily = BpUi,
                                            fontSize = 12.sp,
                                            fontWeight = FontWeight.Medium,
                                            maxLines = 1,
                                            overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                                if ((pill != null && need == null || showProjLink) && meta.isNotEmpty()) Text("·", color = dfaint, fontFamily = BpUi, fontSize = 12.sp)
                                if (meta.isNotEmpty()) {
                                    Text(
                                        streamed(meta),
                                        color = dcs.onSurfaceVariant,
                                        fontFamily = BpUi,
                                        fontSize = 12.sp,
                                        maxLines = 1,
                                        overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                } else {
                                    Spacer(Modifier.weight(1f))
                                }
                                if (r.kind == "wait" && r.actions.isNotEmpty()) {
                                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                                        r.actions.forEachIndexed { idx, a ->
                                            val primary = idx == 0 || a.label == "Resume"
                                            Text(
                                                streamed(Tr.t(a.label)),
                                                color = if (primary) dcs.primary else dcs.onSurfaceVariant,
                                                fontFamily = BpUi,
                                                fontSize = 12.sp,
                                                fontWeight = if (primary) FontWeight.SemiBold else FontWeight.Normal,
                                                maxLines = 1,
                                                modifier = Modifier
                                                    .clickable { DataClient.rowAct(a.action, a.value) }
                                                    .padding(vertical = 2.dp)
                                                    .testTag("home.section.waitact.${r.id}.${a.label}"),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                        if (!atRest && r.kind != "wait" && sectionId != "running" && r.wake.isEmpty() && r.detail.isNotEmpty()) {
                            Text(
                                streamed(remember(r.detail) { r.detail.replace(Regex("""\[([^\]\n]+)]\(file://[^)\n]*\)?"""), "$1") }),
                                color = if (r.word == "needs" || r.word == "failed") dcs.onSurface else dcs.onSurfaceVariant,
                                fontFamily = BpUi,
                                fontSize = 13.sp,
                                maxLines = 2,
                                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                                modifier = Modifier.testTag("home.section.detail.${r.id}"),
                            )
                        }
                        if (r.refs.isNotEmpty()) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                r.refs.take(3).forEach { ref ->
                                    val clickableMod = if (ref.url.isNotEmpty()) Modifier.clickable { runCatching { uriHandler.openUri(ref.url) } } else Modifier
                                    val tint = if (ref.url.isNotEmpty()) dcs.primary else dcs.onSurfaceVariant
                                    Box(clickableMod) {
                                        DMono(ref.label, tint, 11, bold = true)
                                    }
                                }
                            }
                        }
                        if (r.next.isNotEmpty()) {
                            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.Top) {
                                DMono("${Msg.android_find_next}:", dwarn, 11, bold = true)
                                Text(
                                    streamed(r.next),
                                    color = dcs.onSurface,
                                    fontFamily = BpUi,
                                    fontSize = 12.sp,
                                    fontWeight = FontWeight.Medium,
                                    maxLines = 2,
                                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f, fill = false).testTag("home.section.next.${r.id}"),
                                )
                            }
                        }
                    }
                }
                // opens at the row's text inset, not flush with the screen's edge
                DropdownMenu(menu, { menu = false }, offset = DpOffset(indent.dp, 0.dp)) {
                    if (r.wake.isNotEmpty()) {
                        DropdownMenuItem(text = { Text(Msg.menu_wake, fontFamily = BpUi) }, onClick = { menu = false; DataClient.snoozeRow(r.wake) }, modifier = Modifier.testTag("home.section.wake.${r.id}"))
                    }
                    if (r.snooze.isNotEmpty()) {
                        DropdownMenuItem(text = { Text(Msg.tools_snooze, fontFamily = BpUi) }, onClick = { menu = false; snoozeSheet = true }, modifier = Modifier.testTag("home.section.snooze.${r.id}"))
                    }
                    if (r.hide.isNotEmpty()) DropdownMenuItem(text = { Text(Msg.common_hide, fontFamily = BpUi) }, onClick = { menu = false; DataClient.rowAct("thread-hide", r.hide) }, modifier = Modifier.testTag("home.section.hide.${r.id}"))
                    // Move to project… / machine… / folder… opens the hub's list (`sub`); Remove from folder is a `sidebar.act`, every other item a thread.act
                    acts.forEach { m -> DropdownMenuItem(text = { Text(streamed(Tr.t(m.label)), fontFamily = BpUi) }, onClick = { menu = false; if (DMenuItem.isMove(m)) moveSheet = m else if (DMenuItem.isUnfile(m)) DataClient.rowAct(m.action, m.value) else DataClient.sectionThreadAct(r.id, m.id) }, modifier = Modifier.testTag("home.section.${m.id}.${r.id}")) }
                }
            }
            if (need != null) SwarmNeedLine(r, need, indent, { open(r.nav) }, openThread)
        }
    }

    if (canSwipeStart || canSwipeEnd) {
        val swipeState = rememberSwipeToDismissBoxState(
            confirmValueChange = { v ->
                when (v) {
                    SwipeToDismissBoxValue.StartToEnd -> {
                        if (r.wake.isNotEmpty()) DataClient.snoozeRow(r.wake)
                        else if (r.settle.isNotEmpty()) DataClient.sectionThreadAct(r.id, "settle")
                        false
                    }
                    SwipeToDismissBoxValue.EndToStart -> {
                        if (r.snooze.isNotEmpty()) snoozeSheet = true
                        false
                    }
                    SwipeToDismissBoxValue.Settled -> false
                }
            }
        )
        SwipeToDismissBox(
            state = swipeState,
            enableDismissFromStartToEnd = canSwipeStart,
            enableDismissFromEndToStart = canSwipeEnd,
            backgroundContent = {
                val dir = swipeState.dismissDirection
                val isStart = dir == SwipeToDismissBoxValue.StartToEnd
                val bg = when {
                    isStart && r.wake.isNotEmpty() -> dcs.primary
                    isStart -> dok
                    dir == SwipeToDismissBoxValue.EndToStart -> dwarn
                    else -> dcs.surfaceContainerHigh
                }
                val light = dcs.background.luminance() > 0.5f
                val fg = when {
                    isStart && r.wake.isNotEmpty() -> dcs.onPrimary
                    light -> Color.White
                    else -> Color(0xFF06121F)
                }
                val align = if (isStart) Alignment.CenterStart else Alignment.CenterEnd
                val icon = when {
                    isStart && r.wake.isNotEmpty() -> Icons.Default.NotificationsActive
                    isStart -> Icons.Default.Check
                    else -> Icons.Default.Schedule
                }
                val text = when {
                    isStart && r.wake.isNotEmpty() -> Msg.menu_wake
                    isStart -> Msg.menu_settle
                    else -> Msg.tools_snooze
                }
                Box(Modifier.fillMaxSize().background(bg).padding(horizontal = 18.dp), contentAlignment = align) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Icon(icon, text, tint = fg, modifier = Modifier.size(18.dp))
                        DMono(text.uppercase(), fg, 12, bold = true)
                    }
                }
            },
            content = { rowContent() },
        )
    } else {
        rowContent()
    }

    moveSheet?.let { m ->
        ActionSheet(Tr.t(m.label), m.sub, { it.label }, display = { if (it.id == DMenuItem.NEW_FOLDER) Tr.t(it.label) else it.label }, close = { moveSheet = null }) { g ->
            when {
                g.id == DMenuItem.NEW_FOLDER -> DataClient.folderAsk = g.value
                else -> DataClient.rowAct(g.action.ifEmpty { DMenuItem.MOVE_PROJECT }, g.value)
            }
        }
    }

    if (snoozeSheet && r.snooze.isNotEmpty()) {
        ActionSheet(
            Msg.mobile_snooze_for,
            r.snooze.map { opt -> Tr.t(opt.label) to { snoozeSheet = false; DataClient.snoozeRow(opt.value) } },
        ) { snoozeSheet = false }
    }
}

/** A swarm's need under its row: the hub's line and a small button per action; a refusal's words under them. */
@Composable
private fun SwarmNeedLine(r: DSecRow, n: DNeed, indent: Int, board: () -> Unit, openThread: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember(r.id) { mutableStateOf(false) }
    var err by remember(r.id) { mutableStateOf("") }
    fun go(g: NeedGo?) { when (g) {
        NeedGo.Board -> board()
        is NeedGo.Thread -> openThread(g.id)
        is NeedGo.Account -> DataClient.openAccount = g.id
        is NeedGo.Call -> { busy = true; err = ""
            scope.launch { try { go(NeedUi.after(DataClient.call(g.method, g.params))); Swarms.load() } catch (e: Exception) { err = e.message ?: "" } finally { busy = false } } }
        null -> {}
    } }
    Column(Modifier.fillMaxWidth().alpha(if (r.off) .55f else 1f).padding(start = indent.dp, end = 12.dp, bottom = 10.dp).testTag("home.section.need.${r.id}")) {
        DMono(Tr.t(n.line), dcs.error, 11, Modifier.testTag("home.section.need.line.${r.id}"), lines = 2)
        if (n.actions.isNotEmpty()) {
            Spacer(Modifier.height(6.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                n.actions.forEach { a -> DBtn(Tr.t(a.label), false, !busy && NeedUi.press(a) != null, Modifier.testTag("home.section.need.${a.act}.${r.id}"), small = true) { go(NeedUi.press(a)) } }
            }
        }
        if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 11, Modifier.padding(top = 4.dp), lines = 3)
    }
}

/** A Bench project row (min 56dp): icon, title, optional PCB hardware badge, machine dots, and running/needs indicators. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SectionProject(r: DSecRow, faded: Boolean, onClick: () -> Unit, onLong: () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .alpha(if (faded) .55f else 1f)
                .combinedClickable(onClick = onClick, onLongClick = onLong)
                .padding(start = if (r.canFold) 4.dp else 12.dp, end = 12.dp, top = 8.dp, bottom = 8.dp)
                .testTag("home.section.project.${r.key}"),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (r.canFold) {
                Box(Modifier.size(width = 36.dp, height = 40.dp).clickable { DataClient.rowAct(r.fold, r.key) }.testTag("home.section.fold.${r.key}"), contentAlignment = Alignment.Center) {
                    Icon(if (r.folded) Icons.Default.ChevronRight else Icons.Default.ExpandMore, if (r.folded) Msg.common_show else Msg.common_hide, tint = dfaint, modifier = Modifier.size(16.dp))
                }
            }
            if (r.icon == "backplane") androidx.compose.foundation.Image(androidx.compose.ui.res.painterResource(if (dcs.background.luminance() > 0.5f) R.drawable.brand_light else R.drawable.brand_dark), null, Modifier.size(18.dp).testTag("home.section.logo.${r.key}"))
            else Icon(badgeGlyph(r.icon), null, tint = runCatching { Color(android.graphics.Color.parseColor(r.css)) }.getOrDefault(dcs.onSurfaceVariant), modifier = Modifier.size(18.dp).testTag("home.section.icon.${r.key}"))
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(streamed(r.title), Modifier.weight(1f, fill = false), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = if (r.pinned || r.needsCount > 0) FontWeight.Bold else FontWeight.Medium, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                    if (r.pinned) Icon(Icons.Default.PushPin, Msg.tools_pinned, tint = dcs.primary, modifier = Modifier.size(12.dp))
                }
                if (r.dots.size > 1) {
                    Row(horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically) {
                        r.dots.forEach { (here, dim) -> DDot(if (dim) dfaint else if (here) dok else dcs.onSurfaceVariant, 5) }
                    }
                }
            }
            // the other machine it lives on, by the hub's mark (none when its threads below say it)
            r.mark?.let { m -> Spacer(Modifier.width(8.dp)); DMono(m.short + if (m.away) " · " + Msg.android_away else "", dfaint, 11, Modifier.testTag("home.section.machine.${r.key}")) }
            if (r.needsCount > 0) {
                Spacer(Modifier.width(8.dp))
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    Box(Modifier.size(6.dp).background(dcs.error, CircleShape))
                    Text(Msg.sidebar_needs, color = dcs.error, fontFamily = BpUi, fontSize = 11.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
                }
            } else if (r.running > 0) {
                Spacer(Modifier.width(8.dp))
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    Box(Modifier.size(6.dp).background(dcs.primary, CircleShape))
                    Text(streamed(Msg.gpui_sections_running(r.running)), color = dcs.primary, fontFamily = BpUi, fontSize = 11.sp, fontWeight = FontWeight.Medium, maxLines = 1)
                }
            }
            if (r.age.isNotEmpty()) {
                Spacer(Modifier.width(6.dp))
                DMono(r.age, dfaint, 11)
            }
            Spacer(Modifier.width(4.dp))
            Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(16.dp))
        }
    }
}

/** Compact single-line Waiting project row: icon · name · waitTag · waitWhen. Tap opens project; long-press opens menu. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun WaitingProjectRow(r: DSecRow, onClick: () -> Unit, onLong: () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 44.dp)
                .alpha(if (r.off) .55f else 1f)
                .combinedClickable(onClick = onClick, onLongClick = onLong)
                .padding(horizontal = 12.dp, vertical = 6.dp)
                .testTag("home.section.waiting.${r.key}"),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (r.icon == "backplane") androidx.compose.foundation.Image(androidx.compose.ui.res.painterResource(if (dcs.background.luminance() > 0.5f) R.drawable.brand_light else R.drawable.brand_dark), null, Modifier.size(16.dp))
            else Icon(badgeGlyph(r.icon), null, tint = runCatching { Color(android.graphics.Color.parseColor(r.css)) }.getOrDefault(dcs.onSurfaceVariant), modifier = Modifier.size(16.dp))
            Text(streamed(r.title), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            if (r.waitTag.isNotEmpty() || r.waitWhen.isNotEmpty()) {
                val waitText = listOf(r.waitTag, r.waitWhen).filter { it.isNotEmpty() }.joinToString(" · ") { Tr.t(it) }
                Text(streamed(waitText), color = if (r.waitOver) dcs.error else dwarn, fontFamily = BpUi, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1)
            }
        }
    }
}

/** An agenda row (Reminders & tasks section): reminder or open task-board item with schedule, status, and optional jump target. */
@Composable
fun AgendaRow(r: DSecRow, open: (String) -> Unit, openSwarm: (String) -> Unit = {}) {
    val isReminder = r.kind == "reminder"
    val meta = listOf(r.status, r.project).filter { it.isNotEmpty() }.joinToString(" · ")
    val onClick: () -> Unit = {
        when {
            r.nav.startsWith("@room:") -> openSwarm(r.nav.removePrefix("@room:"))
            r.nav.isNotEmpty() -> open(r.nav)
        }
    }
    Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant)) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 50.dp)
                .then(if (r.nav.isNotEmpty()) Modifier.clickable(onClick = onClick) else Modifier)
                .padding(horizontal = 12.dp, vertical = 8.dp)
                .testTag("home.section.agenda.${r.id}"),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                if (isReminder) Icons.Default.Notifications else Icons.Default.Checklist,
                null,
                tint = if (isReminder) dwarn else dcs.primary,
                modifier = Modifier.size(16.dp),
            )
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    streamed(r.title),
                    color = dcs.onSurface,
                    fontFamily = BpUi,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 2,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                )
                if (meta.isNotEmpty()) DMono(meta, dcs.onSurfaceVariant, 11)
            }
            if (r.whenText.isNotEmpty()) {
                DMono(r.whenText, dcs.onSurfaceVariant, 11)
            }
        }
    }
}

/** Inbox tab items: Needs you → Running → Recently finished → Reminders & tasks → Chats → Waiting (collapsible). */
fun LazyListScope.inboxItems(
    inbox: List<DSection>,
    open: (String) -> Unit,
    openSwarm: (String) -> Unit = {},
    openProject: (DSecRow) -> Unit = {},
    menu: (DSecRow) -> Unit = {},
    asks: FocusAsks = FocusAsks(null, emptyList()),
) {
    if (asks.count > 0 && inbox.none { it.id == "needs" }) {
        item("sec:needs") { SectionHead(DSection.needsHead(Msg.sidebar_sections_needs, asks.count), null) }
        askItems(asks)
    }
    for (s in inbox) {
        if (s.kind == "note") {
            item("sec:${s.id}") { NoteSectionRow(s) }
            continue
        }
        val extra = if (s.id == "needs") asks.count else 0
        if (extra == 0 && s.rows.isEmpty() && !(s.fold && s.count > 0)) continue
        item("sec:${s.id}") { SectionHead(s.copy(count = maxOf(s.count, s.rows.size) + extra), null) }
        if (extra > 0) askItems(asks)
        items(s.rows, key = { "sn:${s.id}:${it.id}" }) { r ->
            if (s.kind == "agenda") {
                AgendaRow(r, open = open, openSwarm = openSwarm)
            } else if (s.kind == "waiting" && (r.kind == "project" || r.key.isNotEmpty())) {
                WaitingProjectRow(r, onClick = { openProject(r) }, onLong = { menu(r) })
            } else {
                val faded = s.id == "recent" && !r.unread
                val room = r.swarmRoom
                val openProj: (() -> Unit)? = if (r.projectKey.isNotEmpty()) ({ openProject(r.copy(key = r.projectKey, title = r.project)) }) else null
                if (room != null) SectionThread(r, showProject = true, faded = faded, sectionId = s.id, openThread = open, onOpenProject = openProj) { openSwarm(room) }
                else if (r.kind == "wait") SectionThread(r, showProject = true, faded = faded, sectionId = s.id) {
                    if (r.page.isNotEmpty()) openProject(r.copy(key = r.page))
                }
                else SectionThread(r, showProject = true, faded = faded, sectionId = s.id, onOpenProject = openProj, open = open)
            }
        }
        if (s.more > 0 && s.toggle.isNotEmpty()) {
            item("sec-more:${s.id}") {
                Row(Modifier.fillMaxWidth().clickable { DataClient.toggleSection(s.toggle) }.padding(horizontal = 12.dp, vertical = 8.dp)) {
                    DMono(Msg.gpui_mgmt_checks_more(s.more), dfaint, 11)
                }
            }
        }
    }
}

class FocusAsks(prompt: DSecondMachinePrompt?, conflicts: List<DMemConflict>) {
    val prompt = prompt?.takeIf { it.shown }
    val conflicts = conflicts.filter { it.shown }
    val count = this.conflicts.size + if (this.prompt == null) 0 else 1
}

private fun LazyListScope.askItems(asks: FocusAsks) {
    asks.prompt?.let { prompt -> item("ask:second-machine") { SecondMachinePromptCard(prompt) } }
    items(asks.conflicts, key = { "ask:memory:${it.key}" }) { MemoryConflictCard(it) }
}

@Composable
private fun MemoryConflictCard(conflict: DMemConflict) {
    val text = conflict.text() ?: return
    Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant).testTag("home.ask.memory")) {
        Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(streamed(text), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, lineHeight = 20.sp)
            for (choice in conflict.shownChoices()) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    choice.time()?.let { DMono(it, dcs.onSurfaceVariant, 11) }
                    Text(streamed(choice.preview), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, lineHeight = 19.sp)
                    choice.keep()?.let { label ->
                        DBtn(label, false, enabled = DataClient.memConflictBusy.isEmpty()) {
                            DataClient.memConflictKeep(conflict.key, choice.rn)
                        }
                    }
                }
            }
            if (DataClient.memConflictError == conflict.key) DMono(Msg.android_hub_refused, dcs.error, 12)
        }
        DLine()
    }
}

/** The second-machine prompt as a Needs-you item, in that section's row style: its sentence (two, the catalog's break kept), what may be
 *  pressed (Allow filled, Not now quiet), and under them where to change it later, dim. A press goes to the hub; the item leaves with its answer. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SecondMachinePromptCard(p: DSecondMachinePrompt) {
    val text = p.text() ?: return
    val busy = DataClient.secondMachineBusy
    Column(Modifier.fillMaxWidth().background(dcs.surfaceVariant).testTag("home.ask.second_machine")) {
        Row(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 9.dp, bottom = 10.dp), verticalAlignment = Alignment.Top) {
            Icon(Icons.Outlined.Computer, null, tint = dcs.onSurfaceVariant, modifier = Modifier.padding(top = 2.dp).size(16.dp))
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(streamed(text), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium, modifier = Modifier.testTag("home.ask.second_machine.text"))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    p.buttons().forEach { (id, label, primary) -> DBtn(label, primary, enabled = !busy, modifier = Modifier.testTag("home.ask.second_machine.$id")) { DataClient.secondMachineAct(id) } }
                }
                p.hint()?.let { Text(streamed(it), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, lineHeight = 16.sp, modifier = Modifier.testTag("home.ask.second_machine.hint")) }
            }
        }
        DLine()
    }
}

/** Projects already has its own expandable heading in this list. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun InboxAllClearRow(bub: DataClient.Bot?, openBub: (String) -> Unit) {
    FlowRow(
        Modifier.fillMaxWidth().testTag("inbox.all_clear").padding(horizontal = 14.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Row(Modifier.heightIn(min = 40.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.Check, null, tint = dok, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(6.dp))
            DText(Msg.mobile_inbox_clear, dcs.onSurfaceVariant, 13)
        }
        if (bub != null && bub.thread.isNotEmpty()) {
            Box(Modifier.clip(dShape).clickable { openBub(bub.thread) }.testTag("inbox.clear.bub")
                .heightIn(min = 48.dp).padding(horizontal = 8.dp), contentAlignment = Alignment.Center) {
                DText(Msg.mobile_inbox_talk_bub, dcs.primary, 14, bold = true)
            }
        }
    }
}

/** Whether the Bench draws anything for these sections: a section shows when it has rows or is a fold with something in it (as [benchItems]). */
fun benchShows(bench: List<DSection>): Boolean = bench.any { it.rows.isNotEmpty() || (it.fold && it.count > 0) }

/** Bench tab items: Pinned, Recent (`active`, ≤8), Groups, All projects, Quiet. */
fun LazyListScope.benchItems(bench: List<DSection>, open: (String) -> Unit, page: (DSecRow) -> Unit, menu: (DSecRow) -> Unit, rename: (DSection) -> Unit, openSwarm: (String) -> Unit = {}, roomMenu: (DataClient.Room) -> Unit = {}, openRoom: (DataClient.Room) -> Unit = {}) {
    val asking = DataClient.sections.firstOrNull { it.id == "needs" }?.rows?.mapNotNull { it.swarmRoom }?.toSet() ?: emptySet()
    for (s in bench) {
        if (s.rows.isEmpty() && !(s.fold && s.count > 0)) continue
        item("sec:${s.id}") { SectionHead(s, if (s.rename) ({ rename(s) }) else null) }
        for (p in s.rows) {
            item("sp:${s.id}:${p.key}") { SectionProject(p, s.id == "quiet" || s.id == "archived" || (p.off && p.key.isNotEmpty()), { page(p) }, { menu(p) }) }
            if (Swarms.on() && !p.folded) items(SwarmUi.live(Swarms.all, p.id).filter { it.id !in asking }, key = { "ss:${s.id}:${it.id}" }) { x -> SwarmRow(x) { openSwarm(x.id) } }
            // its plain rooms, as its swarms: gone while it is folded
            items(p.shownRooms, key = { "sr:${s.id}:${it.id}" }) { r -> SectionRoom(r, 28, if (r.delete) ({ roomMenu(r) }) else null) { openRoom(r) } }
            items(p.threads, key = { "st:${s.id}:${it.id}" }) { t -> SectionThread(t, indent = 28, open = open) }
            for (f in p.shownFolders) {
                // open or shut for every device, as a project's own fold
                item("sf-tog:${s.id}:${f.id}") {
                    Row(
                        Modifier.fillMaxWidth().clickable { DataClient.rowAct("folder-fold", f.id) }.heightIn(min = 40.dp).padding(start = 28.dp, end = 12.dp).testTag("home.section.folder.${f.id}"),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(if (f.open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(14.dp))
                        Spacer(Modifier.width(4.dp))
                        Icon(Icons.Outlined.GlyphFolder, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(14.dp))
                        Spacer(Modifier.width(6.dp))
                        DText(f.title, dcs.onSurfaceVariant, 13, Modifier.weight(1f, fill = false), lines = 1)
                        if (f.count > 0) { Spacer(Modifier.width(6.dp)); DMono("${f.count}", dfaint, 11) }
                    }
                }
                items(f.threads, key = { "sf:${s.id}:${f.id}:${it.id}" }) { t -> SectionThread(t, indent = 40, faded = t.faded, open = open) }
            }
            if (!p.folded && (p.doneCount > 0 || p.doneOpen) && p.doneToggle.isNotEmpty()) {
                item("sd-tog:${s.id}:${p.key}") {
                    Row(
                        Modifier.fillMaxWidth().clickable { DataClient.toggleSection(p.doneToggle) }.padding(start = 28.dp, end = 12.dp, top = 6.dp, bottom = 6.dp).testTag("home.section.done.${p.key}"),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(if (p.doneOpen) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(14.dp))
                        Spacer(Modifier.width(4.dp))
                        DMono(Msg.gpui_sections_done(p.doneCount), dfaint, 11)
                    }
                }
                if (p.doneOpen) {
                    items(p.done, key = { "sd:${s.id}:${it.id}" }) { t -> SectionThread(t, indent = 28, open = open) }
                }
            }
        }
    }
}

/** A plain room under its project (its page has the same row): `#` and its name. It has no state of its own; its threads count on the project's row. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SectionRoom(r: DataClient.Room, indent: Int = 12, onLong: (() -> Unit)? = null, open: () -> Unit) {
    Row(Modifier.fillMaxWidth().combinedClickable(onClick = open, onLongClick = onLong).heightIn(min = 40.dp).padding(start = indent.dp, end = 12.dp).testTag("home.section.room.${r.id}"),
        verticalAlignment = Alignment.CenterVertically) {
        DMono("#", dcs.onSurfaceVariant, 13); Spacer(Modifier.width(8.dp))
        DText(r.name, dcs.onSurface, 14, Modifier.weight(1f), lines = 1)
        if (r.mark.isNotEmpty()) DMono(r.mark, dfaint, 11)
    }
}

private const val PIN = "project-pin"
private const val MOVE = "group-move"
private const val ARCHIVE = "project-archive"
private const val NEW_GROUP = "new-group"
private const val PROJECT_WAIT = "project-wait"
private const val WAIT_MORE = "wait-more"
/** A project row's long press: the hub's menu (Pin, New swarm, Rename, Badge, Move to group, Archive, Remove project); Move to group lists the
 *  other groups and New group…; Remove asks first and only takes the project off Backplane's list. An older hub sends no menu: pin, badge, moves. */
@Composable
fun SectionProjectMenu(p: DSecRow, newSwarm: (String) -> Unit = {}, close: () -> Unit) {
    var shown by remember(p.key) { mutableStateOf(true) }
    var step by remember(p.key) { mutableStateOf("") }   // "" | move | rename | new-group | remove | badge
    var moveShown by remember(p.key) { mutableStateOf(true) }
    val proj = DataClient.projects.firstOrNull { it.id == p.id }
    val items = DMenuItem.phone(p.menu, Swarms.on())
    // the sheet shut and nothing after it (a press that opens a second box sets `step` in the same click)
    if (!shown && step.isEmpty()) LaunchedEffect(Unit) { close() }
    val done: () -> Unit = { step = ""; shown = false }
    if (items.isEmpty()) {
        if (step == "badge" && proj != null) { BadgeSheet(proj) { done(); close() }; return }
        val moves = DataClient.groupsTo.map { (gid, label) -> val go: () -> Unit = { DataClient.rowAct(MOVE, p.key + "\u001f" + gid) }; Msg.gpui_sections_move_to(label) to go }
        val actions = listOf((if (p.pinned) Msg.sidebar_sections_unpin else Msg.sidebar_sections_pin) to { DataClient.rowAct(PIN, p.key) }) + (if (proj != null) listOf(Msg.gpui_badge to { step = "badge" }) else emptyList()) + (if (Swarms.on()) listOf(Msg.android_swarm_new to { newSwarm(p.id) }) else emptyList()) + moves
        if (shown) ActionSheet(p.title, actions, { it.first }, close = { shown = false }) { it.second() }
        return
    }
    fun value(id: String) = items.firstOrNull { it.id == id }?.value ?: ""
    if (shown) ActionSheet(p.title, items.map { it -> Tr.t(it.label) to {
        when (it.id) {
            "pin" -> DataClient.rowAct(PIN, it.value)
            "swarm" -> newSwarm(p.id)
            "resume" -> DataClient.rowAct(it.action.ifEmpty { PROJECT_WAIT }, it.value)
            "archive", "quiet" -> DataClient.rowAct(ARCHIVE, it.value) // Make quiet / Back to Active (an older hub: Archive)
            "rename", "badge", "move", "remove", "wait", WAIT_MORE -> step = it.id
            DMenuItem.NEW_FOLDER -> DataClient.folderAsk = it.value
            else -> {}
        }
    } }) { shown = false }
    when (step) {
        "badge" -> if (proj != null) BadgeSheet(proj) { done() } else done()
        "rename" -> TextPrompt(Msg.android_project_rename, p.title, Msg.menu_rename, done) { DataClient.projectAct(value("rename"), "rename", it) }
        NEW_GROUP -> TextPrompt(Msg.sidebar_sections_new_group_title, "", Msg.common_create, done) { DataClient.rowAct(MOVE, p.key + "\u001f+" + it) }
        "remove" -> ActionSheet(Msg.sidebar_sections_remove_ask(p.title), listOf("Remove project" to { DataClient.projectAct(value("remove"), "remove") }, "Keep it" to {}), done)
        "wait", WAIT_MORE -> {
            val sub = items.firstOrNull { it.id == step }?.sub.orEmpty()
            val title = items.firstOrNull { it.id == step }?.label ?: ""
            if (moveShown) ActionSheet(Tr.t(title), sub.map { g -> Tr.t(g.label) to { DataClient.rowAct(g.action.ifEmpty { PROJECT_WAIT }, g.value) } }) { moveShown = false }
            else LaunchedEffect(Unit) { done() }
        }
        // the other groups, then New group…; a pick shuts the sheet (`moveShown`), New group… asks its name next
        "move" -> { val sub = items.firstOrNull { it.id == "move" }?.sub.orEmpty()
            if (moveShown) ActionSheet(Msg.sidebar_sections_move, sub, { it.label },
                display = { SidebarText.groupTarget(it.label, it.id, it.value) }, close = { moveShown = false }) { g ->
                if (g.id == NEW_GROUP) step = NEW_GROUP else DataClient.rowAct(MOVE, g.value)
            }
            else LaunchedEffect(Unit) { done() } }
    }
}
/** New folder…: its name, then the hub makes it, with the thread in it when the press was a thread's. Asked once for the whole app: the row that
 *  was pressed may move or leave the list meanwhile. */
@Composable
internal fun NewFolderAsk() {
    val value = DataClient.folderAsk
    if (value.isNotEmpty()) TextPrompt(Msg.gpui_sections_folder_new, "", Msg.common_create, { DataClient.folderAsk = "" }) { name ->
        DMenuItem.folderNamed(value, name)?.let { DataClient.rowAct(DMenuItem.FOLDER_NEW, it) }
    }
}
/** A folded note of a project's page (README, Goal & notes): the head as a section's, the text in the app's Markdown when opened; `load` runs then. */
@Composable
private fun ProjectNote(title: String, tag: String, empty: String, project: String = "", load: suspend () -> String?) {
    var open by remember { mutableStateOf(false) }
    var text by remember(project) { mutableStateOf<String?>(null) }
    var error by remember(project) { mutableStateOf("") }
    LaunchedEffect(project, open, DataClient.conn) {
        if (open && text == null) {
            error = ""
            try { text = load().orEmpty() }
            catch (e: kotlinx.coroutines.CancellationException) { throw e }
            catch (e: Exception) { error = e.message.orEmpty().ifBlank { Msg.android_failed_generic } }
        }
    }
    Column(Modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth().height(36.dp).clickable { open = !open }.padding(start = 12.dp, top = 6.dp).testTag("project.page.$tag"), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp))
            DMono(title, dcs.onSurfaceVariant, 11)
        }
        if (open && error.isNotEmpty()) DMono(Tr.t(error), dcs.error, 12, Modifier.padding(14.dp), lines = 3)
        else if (open) when (val t = text) {
            null -> DMono(Msg.viewer_loading, dfaint, 12, Modifier.padding(horizontal = 14.dp, vertical = 6.dp))
            else -> if (t.isBlank()) DMono(empty, dfaint, 12, Modifier.padding(horizontal = 14.dp, vertical = 6.dp), lines = 4)
                else MdText(t, Modifier.padding(horizontal = 14.dp, vertical = 6.dp).testTag("project.page.$tag.text"), thread = if (project.isNotEmpty()) "project-home-$project" else null, project = project)
        }
    }
}
@Composable
fun SectionRename(s: DSection, close: () -> Unit) { TextPrompt(Msg.sidebar_sections_rename, s.title, Msg.menu_rename, close) { DataClient.rowAct("group-rename", s.group + "\u001f" + it) } }

/** A project's spend, as the hub says it (host present/tokstats.rs `project`): tokens and estimated cost of every thread of the project, what the
 *  total leaves out (`notes`: models with no cost data, turns that ended without usage), and its biggest models. Null when nothing ran yet. */
data class DProjectUsage(val chip: String, val tokens: String, val cost: String, val tip: String, val complete: Boolean, val notes: List<String>, val models: List<Triple<String, String, String>>, val more: String, val note: String) {
    companion object {
        fun of(o: JSONObject?): DProjectUsage? {
            if (o == null || o.optString("chip").isEmpty()) return null
            val ns = o.optJSONArray("notes"); val ms = o.optJSONArray("models")
            return DProjectUsage(o.optString("chip"), o.optString("tokens"), o.optString("cost"), o.optString("tip"), o.optBoolean("complete", true),
                (0 until (ns?.length() ?: 0)).map { ns!!.optString(it) },
                (0 until (ms?.length() ?: 0)).map { ms!!.getJSONObject(it).let { m -> Triple(m.optString("model"), m.optString("tokens"), m.optString("cost")) } },
                o.optString("more"), o.optString("note"))
        }
    }
}

/** The project page's spend line under its folder: tokens and estimated cost, "+" when some of it has no cost; a tap shows what it is made of. */
@Composable
fun ProjectUsageLine(u: DProjectUsage) {
    var open by remember(u) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().clickable { open = !open }.padding(horizontal = 12.dp).padding(bottom = 8.dp).testTag("project.page.usage")) {
        DMono(u.chip, if (u.complete) dcs.onSurfaceVariant else dwarn, 11)
        if (open) {
            DMono(u.tip, dfaint, 10, Modifier.padding(top = 4.dp), lines = 2)
            u.models.forEach { (m, t, c) -> Row(Modifier.fillMaxWidth().padding(top = 2.dp)) { DMono(Tr.t(m), dcs.onSurface, 11, Modifier.weight(1f)); DMono("$t · $c", dcs.onSurfaceVariant, 11) } }
            if (u.more.isNotEmpty()) DMono(u.more, dfaint, 11, Modifier.padding(top = 2.dp))
            u.notes.forEach { DMono(Tr.t(it), dwarn, 11, Modifier.padding(top = 4.dp), lines = 3) }
            if (u.note.isNotEmpty()) DMono(Tr.t(u.note), dfaint, 10, Modifier.padding(top = 4.dp), lines = 3)
        }
    }
}

/** Each project page's open folds ("<key>/done", "<key>/older") for this app run: the page comes back as it was left after a thread opened from it. */
private val pageFolds = androidx.compose.runtime.mutableStateMapOf<String, Boolean>()

/** A project's page: running, then needs you, then recent, then Done (n) folded; every machine's threads. */
@Composable
fun ProjectPageScreen(p: DSecRow, open: (String) -> Unit, newThread: (String) -> Unit, openSwarm: (String) -> Unit = {}, openViewer: (String, String) -> Unit = { _, _ -> }, openRoom: (DataClient.Room) -> Unit = {}, back: () -> Unit) {
    val done = pageFolds[p.key + "/done"] == true
    // a long Done list: its newest rows, the rest behind the hub's "Older (m)" (`page-older`)
    val older = pageFolds[p.key + "/older"] == true
    var lists by remember { mutableStateOf<List<DSection>?>(null) }
    // record this visit on the hub so the Recent bench order follows this phone too
    LaunchedEffect(p.key) { DataClient.visitProject(p.key) }
    LaunchedEffect(p.key, done, older, DataClient.sections) { lists = DataClient.projectPage(p.key, done, older) }
    Column(Modifier.fillMaxSize().background(dcs.surfaceVariant)) {
        DBar(p.title, back)
        // New thread in this project: its New thread screen says where it runs and has the machine picker (projects.list's row of the same key)
        DataClient.projects.firstOrNull { it.key.isNotEmpty() && it.key == p.key }?.let { pr ->
            // Buy it beside New thread, as a thread's header has it: the hub's button for this project. It sits at the end of the New thread row, where a
            // thumb lands, and a buy thread starts an agent's turn at once: a press asks first, and only its answer makes the buy thread and opens it
            var buy by remember(pr.id) { mutableStateOf<DataClient.Buy?>(null) }; var buying by remember(pr.id) { mutableStateOf(false) }; var failed by remember(pr.id) { mutableStateOf("") }
            var asking by remember(pr.id) { mutableStateOf(false) }
            val scope = rememberCoroutineScope()
            LaunchedEffect(pr.id, DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE) runCatching { DataClient.buyOfProject(pr.id) }.onSuccess { buy = it } }
            // both 48 dp tall at least: 14 sp text and its padding alone make 45 dp
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f).heightIn(min = 48.dp).clickable { newThread(pr.id) }.testTag("project.page.new"), contentAlignment = Alignment.CenterStart) { DText("+ " + Msg.android_thread_new_in(pr.title), dcs.primary, 14, Modifier.padding(horizontal = 12.dp, vertical = 12.dp), lines = 1) }
                buy?.let { b ->
                    Box(Modifier.heightIn(min = 48.dp).clickable(enabled = !buying) { asking = true }.testTag("project.page.buy"), contentAlignment = Alignment.Center) { DText(Tr.t(b.label), dcs.primary, 14, Modifier.padding(horizontal = 12.dp, vertical = 12.dp), bold = true, lines = 1) }
                    if (asking) AlertDialog(onDismissRequest = { asking = false }, shape = dShapeDialog,
                        title = { Text(streamed(Msg.android_buy_ask(pr.title)), fontFamily = BpUi, fontSize = 16.sp, fontWeight = FontWeight.SemiBold) },
                        text = if (b.tip.isEmpty()) null else { { Text(streamed(Tr.t(b.tip)), fontFamily = BpUi, fontSize = 14.sp) } },
                        confirmButton = { DBtn(Msg.android_buy_it, true, modifier = Modifier.testTag("project.page.buy.confirm")) { asking = false; buying = true; failed = ""
                            scope.launch { try { val t = DataClient.buy(b.thread); if (t.isNotEmpty()) open(t) } catch (e: Exception) { failed = e.message ?: Msg.android_buy_failed } finally { buying = false } } } },
                        dismissButton = { DBtn(Msg.common_cancel, false, modifier = Modifier.testTag("project.page.buy.cancel")) { asking = false } })
                }
            }
            if (failed.isNotEmpty()) DMono(failed, dcs.error, 11, Modifier.padding(horizontal = 12.dp, vertical = 4.dp), lines = 3)
            // what the project is, as the desktop's project page opens: its goal (a tap shows it whole) and its boards
            var card by remember(pr.id) { mutableStateOf<DataClient.ProjectCard?>(null) }
            var whole by remember(pr.id) { mutableStateOf(false) }
            LaunchedEffect(pr.id, DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE) runCatching { DataClient.projectCard(pr.id) }.onSuccess { card = it } }
            // as the desktop's project page: the folder (selectable, so it can be copied), and the viewer on the project itself without a thread
            // (`project-home-<id>`, the hub's own folder of a project): Board, Schematic and 3D when it has a board, Files always
            if (pr.root.isNotEmpty()) androidx.compose.foundation.text.selection.SelectionContainer { DMono(pr.root, dfaint, 11, Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 6.dp).testTag("project.page.path"), lines = 2) }
            // the folder is not there any more (the hub's `gone`): said under the path, as the desktop's page does
            if (pr.gone) DMono(Msg.android_project_gone, dcs.error, 12, Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 6.dp).testTag("project.page.gone"))
            // what every thread of the project cost (tokens, estimated cost, and what it leaves out), as the desktop's page says it
            DataClient.pageUsage[p.key]?.let { ProjectUsageLine(it) }
            val hasProjectRail = DataClient.has("rail") && DataClient.has("rail.project")
            val hasGerbers = DataClient.has("gerbers")
            var projectRail by remember(pr.id) { mutableStateOf(ProjectRailState(projectId = pr.id)) }
            var hostError by remember(pr.id) { mutableStateOf("") }
            if (hostError.isNotEmpty()) DMono(Tr.t(hostError), dcs.error, 12, Modifier.padding(12.dp), lines = 3)
            var ensuringTab by remember(pr.id) { mutableStateOf("") }
            LaunchedEffect(pr.id, DataClient.conn, hasProjectRail, DataClient.sections) {
                val (nextState, req) = projectRail.beginRequest(pr.id, hasRail = hasProjectRail)
                projectRail = nextState
                if (DataClient.conn != DataClient.Conn.ONLINE || !hasProjectRail || !ViewerRail.canUseProjectRail(pr.id)) return@LaunchedEffect
                runCatching { DataClient.viewerRailProject(pr.id, prefer = req.prefer) }
                    .onSuccess { got -> projectRail = projectRail.onReply(req, got, hasRail = DataClient.has("rail") && DataClient.has("rail.project")) }
                    .onFailure { projectRail = projectRail.onFailure(req, hasRail = DataClient.has("rail") && DataClient.has("rail.project")) }
            }
            val railStrip = remember(projectRail, hasProjectRail, hasGerbers, card) {
                projectRail.strip(hasRail = hasProjectRail, gerbersSupported = hasGerbers, hasBoards = card?.boards?.isNotEmpty() == true)
            }
            Row(
                Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp).padding(bottom = 10.dp).testTag("project.page.tools"),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (!pr.gone) EditorMenu("project-home-" + pr.id, "")
                railStrip.forEachIndexed { idx, item ->
                    if (idx > 0 && item.group.isNotEmpty() && railStrip[idx - 1].group.isNotEmpty() && item.group != railStrip[idx - 1].group) {
                        Box(Modifier.width(1.dp).height(18.dp).background(dcs.outlineVariant))
                    }
                    val label = Tr.t(item.label.ifEmpty { item.tab })
                    val enabled = !item.disabled && ensuringTab.isEmpty()
                    Row(
                        Modifier
                            .heightIn(min = 34.dp)
                            .clip(dShape)
                            .background(dcs.surface)
                            .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
                            .alpha(if (item.disabled) .45f else 1f)
                            .clickable(enabled = enabled) {
                                val target = projectRail.targetForTap(item) ?: return@clickable
                                if (target.needsEnsure) {
                                    hostError = ""
                                    ensuringTab = target.tab
                                    scope.launch {
                                        try {
                                            val ensured = runCatching {
                                                DataClient.viewerRailProject(
                                                    pr.id,
                                                    page = ViewerRail.idForTab(target.tab),
                                                    diff = target.tab == "Diff",
                                                    prefer = projectRail.host,
                                                    ensure = true,
                                                )
                                            }.getOrElse { e ->
                                                if (e is kotlinx.coroutines.CancellationException) throw e
                                                hostError = e.message.orEmpty().ifBlank { Msg.android_failed_generic }
                                                return@launch
                                            }
                                            val resolvedHost = ensured.host
                                            if (resolvedHost.isBlank() || ViewerRail.isProjectHome(resolvedHost)) {
                                                hostError = Msg.android_failed_generic
                                                return@launch
                                            }
                                            projectRail = projectRail.applyEnsuredHost(resolvedHost)
                                            DataClient.openViewerTab = target.tab
                                            openViewer(resolvedHost, "")
                                        } finally {
                                            ensuringTab = ""
                                        }
                                    }
                                } else {
                                    DataClient.openViewerTab = target.tab
                                    openViewer(target.threadId, "")
                                }
                            }
                            .padding(horizontal = 10.dp, vertical = 6.dp)
                            .testTag("project.page.tool.${item.tab}"),
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        DText(label, if (item.disabled) dfaint else dcs.onSurface, 12, bold = true, lines = 1)
                        item.badge?.let { ViewerRailBadgeChip(it, activeTab = false) }
                    }
                }
            }
            // more than one board: each opens on its own, as the desktop's project page lists them (one board: Board above is it)
            var boards by remember(pr.id) { mutableStateOf<List<String>>(emptyList()) }
            LaunchedEffect(pr.id, DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE) runCatching { DataClient.projectBoards(pr.id) }.onSuccess { boards = it } }
            if (boards.size > 1) Column(Modifier.fillMaxWidth().padding(bottom = 6.dp).testTag("project.page.boards")) {
                boards.forEach { b -> Row(Modifier.fillMaxWidth().clickable { openViewer("project-home-" + pr.id, b) }.padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Default.DeveloperBoard, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(8.dp))
                    DMono(b, dcs.onSurface, 12, Modifier.weight(1f), lines = 2); Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(16.dp))
                } }
            }
            card?.takeIf { it.goal.isNotEmpty() || it.boards.isNotEmpty() || it.leadDays > 0 || it.estimateWarnings.isNotEmpty() }?.let { c ->
                Column(Modifier.fillMaxWidth().background(dcs.surface).clickable(enabled = c.goal.isNotEmpty()) { whole = !whole }.padding(horizontal = 12.dp, vertical = 8.dp).testTag("project.page.card")) {
                    if (c.goal.isNotEmpty()) DText(c.goal, dcs.onSurface, 13, lines = if (whole) 20 else 2)
                    if (c.boards.isNotEmpty()) DMono(Msg.android_viewer_boards.uppercase() + "  " + c.boards.joinToString(" · "), dcs.onSurfaceVariant, 10, Modifier.padding(top = if (c.goal.isNotEmpty()) 4.dp else 0.dp), lines = 2)
                    if (c.leadDays > 0) DMono(Msg.order_lead_days(c.leadDays), dcs.onSurfaceVariant, 11, Modifier.padding(top = 4.dp).testTag("project.page.lead"))
                    if (c.estimateWarnings.isNotEmpty()) DMono(Msg.order_estimate_warnings(c.estimateWarnings), dwarn, 11, Modifier.padding(top = 4.dp).testTag("project.page.warnings"), lines = 4)
                }
                DLine()
            }
        }
        val ls = lists
        val notesOf = DataClient.projects.firstOrNull { it.key.isNotEmpty() && it.key == p.key }
        var readme by remember(notesOf?.id) { mutableStateOf<String?>(null) }
        LaunchedEffect(notesOf?.id, DataClient.conn) { if (notesOf != null && DataClient.conn == DataClient.Conn.ONLINE) readme = DataClient.fileBytes("project-home-" + notesOf.id, "README.md")?.toString(Charsets.UTF_8) }
        if (ls == null) { DMono(Msg.viewer_loading, dfaint, 12, Modifier.padding(16.dp)); return@Column }
        val rooms = DataClient.pageRooms[p.key].orEmpty()
        LazyColumn(Modifier.fillMaxSize().testTag("project.page")) {
            if (rooms.isNotEmpty()) {
                item("pg:rooms") { DMono(Msg.plane_heading_rooms.uppercase(), dcs.onSurfaceVariant, 11, Modifier.padding(start = 12.dp, top = 12.dp, bottom = 4.dp)) }
                items(rooms, key = { "pgr:${it.id}" }) { r -> SectionRoom(r) { openRoom(r) } }
            }
            for (s in ls) {
                if (s.rows.isEmpty() && !(s.fold && s.count > 0)) continue
                item("pg:${s.id}") {
                    Row(Modifier.fillMaxWidth().height(36.dp).clickable(enabled = s.fold) { if (s.toggle == "page-older") pageFolds[p.key + "/older"] = !older else pageFolds[p.key + "/done"] = !done }.padding(start = 12.dp, top = 6.dp).testTag("project.page.${s.id}"), verticalAlignment = Alignment.CenterVertically) {
                        if (s.fold) { Icon(if (s.open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(6.dp)) }
                        DMono(Tr.t(s.title).uppercase(), dcs.onSurfaceVariant, 11)
                    }
                }
                items(s.rows, key = { "pgt:${s.id}:${it.id}" }) { r -> val room = r.swarmRoom; SectionThread(r, openThread = open) { if (room != null) openSwarm(room) else open(it) } }
            }
            if (ls.all { it.rows.isEmpty() && it.count == 0 }) item("pg:none") { DMono(Msg.android_threads_none, dfaint, 12, Modifier.padding(16.dp)) }
            // under the threads, as the desktop's project page: its README (when it has one) and its goal and notes, folded, read-only
            notesOf?.let { pr ->
                if (readme != null) item("pg:readme") { ProjectNote(Msg.gpui_readme.uppercase(), "readme", "", project = pr.id) { readme } }
                if (DataClient.has("projecthome")) item("pg:goal") { ProjectNote(Msg.gpui_goal_notes, "goal", Msg.gpui_no_goal_yet_ask_an, project = pr.id) { DataClient.projectIntent(pr.id) } }
            }
        }
    }
}
