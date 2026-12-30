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
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.PersonAdd
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

// Swarms (feature `swarm`, docs/SWARM.md "Client data"): a permanent room whose members are threads, peers with no lead. The project list shows each
// live swarm once (its member threads are left out); its screen is the board as one feed, the members' chips, the state with Pause/Resume and Stop.
// A swarm across linked machines (the hub's bots/xswarm.rs) is drawn in the hub's own words, the same on every client: a member elsewhere has a
// `machine` (its badge, `@Desk`, on its chip, posts and claims; a member here has none), `room.sync` says where the swarm runs and what is wrong
// or was just put right, a claim has its `line`, and the sheets offer the hub's `places` (This machine, then each linked one).

/** `spans`: one across machines says where, in the hub's line ("2 on Desk", "home: Bench · offline"); "" for a swarm of this machine alone. */
data class DSwarm(val id: String, val name: String, val project: String, val goal: String, val state: String, val reason: String, val members: Int, val last: Long, val spans: String = "")
/** Where a member may run, as the hub words it: `value` is the machine's link ("" for this machine); one that does not answer has a `note` and is not `ok`. */
data class DSwarmPlace(val value: String, val label: String, val note: String = "", val ok: Boolean = true)
/** `room.sync` of a swarm across machines: `state` live, reconnecting or offline, and the hub's two lines: `title` (where it runs) and `say` (what is
 *  wrong, or was just put right; `tone` warn or ok). */
data class DSwarmSync(val role: String, val state: String, val title: String, val say: String, val tone: String, val pending: Int)
data class DSwarmRoom(val id: String, val name: String, val project: String, val goal: String, val state: String, val reason: String, val by: String,
    val sync: DSwarmSync? = null, val places: List<DSwarmPlace> = emptyList())
/** One on another machine: `machine` is that machine's name ("" here), `reachSay` what is wrong with reaching it ("" while it answers), `about` the
 *  hub's sentence of it (its machine, the link's state, when it was last heard). */
data class DSwarmMember(val member: String, val thread: String, val name: String, val color: String, val provider: String, val model: String, val role: String, val state: String, val title: String,
    val machine: String = "", val reachSay: String = "", val about: String = "")
data class DSwarmPost(val id: String, val from: String, val thread: String, val color: String, val text: String, val tags: List<String>, val reply: String, val mentions: List<String>,
    val files: List<String>, val guard: Boolean, val held: String, val at: Long, val copy: List<CopyPiece>? = null, val images: List<String> = emptyList(),
    /** its author's machine ("" for one here) */
    val machine: String = "",
    /** made on a copy while the swarm's home is away: it waits to be sent, and says for which machine */
    val pending: Boolean = false, val pendingSay: String = "",
    /** what the hub calls the Backplane references of the text */
    val links: List<DNamedLink> = emptyList())
/** `line`: in a swarm across machines the claim in one line ("held by critic@Desk", "waiting for builder"); `say` is set when its holder's machine is out of reach. */
data class DSwarmClaim(val post: String, val thread: String, val files: List<String>, val state: String, val line: String = "", val say: String = "")
data class DSwarmBoard(val room: DSwarmRoom, val members: List<DSwarmMember>, val posts: List<DSwarmPost>, val claims: List<DSwarmClaim>)
data class DModel(val value: String, val label: String, val ok: Boolean, val why: String)
/** One member row of New swarm and Add member: what `swarm.create` and `swarm.act add` send. */
data class DSwarmPick(val provider: String, val model: String = "", val role: String = "", /** the linked machine it is to run on (a place's `value`), "" for this machine */ val machine: String = "") {
    fun json(): JSONObject = JSONObject().put("provider", provider).also { if (model.isNotEmpty()) it.put("model", model); if (role.isNotBlank()) it.put("role", role.trim()); if (machine.isNotEmpty()) it.put("machine", machine) }
}

private fun JSONObject.s(k: String): String = if (isNull(k)) "" else optString(k, "")
/** the hub writes a room post's time in seconds; the phone's clock reads ms */
internal fun swarmMs(t: Long) = if (t in 1 until 100_000_000_000L) t * 1000 else t
private fun <T> JSONArray?.objs(f: (JSONObject) -> T): List<T> = if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }.map(f)

object SwarmParse {
    fun images(o: JSONObject) = o.optJSONArray("images").nonEmptyStrings()
    /** Whether a room link opens a swarm's board: the hub's `link.resolve` says so (`swarm`), or the swarm list here knows the room. */
    fun linkOpensBoard(swarm: Boolean, room: String, known: List<String>) = swarm || room in known
    fun swarm(o: JSONObject) = DSwarm(o.s("id"), o.s("name"), o.s("project"), o.s("goal"), o.s("state"), o.s("reason"), o.optInt("members", 0), swarmMs(o.optLong("last", 0)), o.s("spans"))
    fun list(o: JSONObject) = o.optJSONArray("swarms").objs(::swarm)
    fun place(o: JSONObject) = DSwarmPlace(o.s("value"), o.s("label"), o.s("note"), o.optBoolean("ok", true))
    /** `swarm.list`'s `machines`: where a new swarm's member may run (empty with no machine linked) */
    fun places(o: JSONObject) = o.optJSONArray("machines").objs(::place)
    fun sync(o: JSONObject?) = o?.let { DSwarmSync(it.s("role"), it.s("state"), it.s("title"), it.s("say"), it.s("tone"), it.optInt("pending", 0)) }
    fun board(o: JSONObject): DSwarmBoard {
        val r = o.optJSONObject("room") ?: JSONObject()
        return DSwarmBoard(DSwarmRoom(r.s("id"), r.s("name"), r.s("project"), r.s("goal"), r.s("state"), r.s("reason"), r.s("by"), sync(r.optJSONObject("sync")), r.optJSONArray("places").objs(::place)),
            o.optJSONArray("members").objs { DSwarmMember(it.s("member"), it.s("thread"), it.s("name"), it.s("color"), it.s("provider"), it.s("model"), it.s("role"), it.s("state"), it.s("title"),
                it.s("machine"), it.s("reachSay"), it.s("about")) },
            o.optJSONArray("posts").objs { DSwarmPost(it.s("id"), it.s("from"), it.s("thread"), it.s("color"), it.s("text"), it.optJSONArray("tags").nonEmptyStrings(), it.s("reply"), it.optJSONArray("mentions").nonEmptyStrings(),
                it.optJSONArray("files").nonEmptyStrings(), it.optBoolean("guard"), if (it.opt("held") is String) it.s("held") else if (it.optBoolean("held")) "held" else "", swarmMs(it.optLong("at", 0)), parseCopy(it.optJSONArray("copy")), images(it),
                it.s("machine"), it.optBoolean("pending"), it.s("pendingSay"), parseNamedLinks(it.optJSONArray("links"))) },
            o.optJSONArray("claims").objs { DSwarmClaim(it.s("post"), it.s("thread"), it.optJSONArray("files").nonEmptyStrings(), it.s("state"), it.s("line"), it.s("say")) })
    }
    /** `models.list`: provider -> its models, in the hub's order. */
    fun models(o: JSONObject): List<Pair<String, List<DModel>>> {
        val m = o.optJSONObject("models") ?: return emptyList()
        return m.keys().asSequence().toList().mapNotNull { k -> m.optJSONArray(k)?.let { a -> k to a.objs { DModel(it.s("value"), it.s("label").ifEmpty { it.s("value") }, it.optBoolean("ok", true), it.s("why")) } } }
    }
}

/** What the swarm UI decides, pure (tested in SwarmUiTest). */
object SwarmUi {
    fun canPost(text: String, count: Int) = text.isNotBlank() || count > 0
    const val MIN = 2; const val MAX = 128
    /** the swarms a project's list shows: active or paused, as the hub ordered them (newest first) */
    fun live(all: List<DSwarm>, project: String) = all.filter { it.project == project && (it.state == "active" || it.state == "paused") }
    fun ended(state: String) = state == "stopped" || state == "done"
    /** the state line's buttons: the swarm.act action of each */
    fun controls(state: String): List<String> = when (state) { "active" -> listOf("pause", "stop"); "paused" -> listOf("resume", "stop"); else -> emptyList() }
    /** a re-read with `since` appended to what is shown: newer posts after, one per id (a post read again replaces its copy) */
    fun merge(old: DSwarmBoard?, fresh: DSwarmBoard, since: String): DSwarmBoard {
        if (old == null || since.isEmpty()) return fresh
        // A state-only update can reuse the history unless waiting posts need removing.
        if (fresh.posts.isEmpty() && old.posts.none { it.pending }) return fresh.copy(posts = old.posts)
        val ids = fresh.posts.map { it.id }.toSet()
        // a post that waited for the swarm's home is listed again while it waits, and under its board id once it was sent
        return fresh.copy(posts = old.posts.filter { it.id !in ids && !it.pending } + fresh.posts)
    }
    /** the id to read after: the newest post shown, never a guard's local one nor one that still waits to be sent */
    fun since(b: DSwarmBoard?) = b?.posts?.lastOrNull { !it.pending }?.id ?: ""
    /** the badge of a member that runs on another machine: `@<machine>`; null for a member here (no badge is drawn) */
    fun badge(machine: String): String? = if (machine.isEmpty()) null else "@$machine"
    /** whether a post's author runs on a machine that does not answer now (its badge takes the warning colour) */
    fun off(p: DSwarmPost, members: List<DSwarmMember>) = p.thread.isNotEmpty() && members.any { it.thread == p.thread && it.reachSay.isNotEmpty() }
    /** a claim's line in a swarm across machines, and whether its holder is out of reach; null for a swarm of one machine (the plain waiting mark is drawn) */
    fun claimLine(p: DSwarmPost, claims: List<DSwarmClaim>): Pair<String, Boolean>? = claims.firstOrNull { it.post == p.id && it.line.isNotEmpty() }?.let { it.line to it.say.isNotEmpty() }
    /** a place as its picker row says it: its label, with its note ("Desk · offline") */
    fun placeLabel(p: DSwarmPlace) = if (p.note.isEmpty()) p.label else p.label + " · " + p.note
    /** the place a pick is on, as the picker's button says it: the first (This machine) when its machine is not among them */
    fun placeLabel(machine: String, places: List<DSwarmPlace>) = (places.firstOrNull { it.value == machine } ?: places.firstOrNull())?.let { placeLabel(it) } ?: ""
    /** a claim post's mark: "waiting" while a peer holds a file it names, "held" while it is open, "" once a done answered it */
    fun claim(p: DSwarmPost, claims: List<DSwarmClaim>) = if ("claim" !in p.tags) "" else claims.firstOrNull { it.post == p.id }?.state ?: ""
    fun synthesis(p: DSwarmPost) = "synthesis" in p.tags
    /** whether a swarm post renders as the person's right-aligned user bubble (matching regular thread user messages) */
    fun isUserBubble(p: DSwarmPost) = !p.guard && !synthesis(p) && (p.from.isEmpty() || (p.from == "you" && p.thread.isEmpty()))
    /** whether a plain room post is from the person (`from` is "you" or empty) */
    fun isRoomPostMine(from: String) = from.isEmpty() || from == "you"
    /** a held post is dimmed, with why; a guard's own post is held by nature (it wakes nobody) and stays plain grey */
    fun dimmed(p: DSwarmPost) = (p.held.isNotEmpty() || p.pending) && !p.guard
    /** the tags drawn as labels: synthesis is drawn as the box it sits in, not as a label */
    fun labels(p: DSwarmPost) = if (p.guard) emptyList() else p.tags.filter { it != "synthesis" }
    fun canCreate(topic: String, members: List<DSwarmPick>) = topic.isNotBlank() && members.size in MIN..MAX && members.all { it.provider.isNotEmpty() }
    /** a member's chip opens its thread; a removed member, or a bot, has none to open */
    fun opens(m: DSwarmMember) = m.thread.isNotEmpty() && m.state != "removed"
    /** a new member row: the first provider whose model can run here */
    fun firstPick(models: List<Pair<String, List<DModel>>>): DSwarmPick = DSwarmPick(models.firstOrNull { (_, l) -> l.any { it.ok } }?.first ?: models.firstOrNull()?.first ?: "claude")
}

/** The swarms this hub has (swarm.list), read again on a `swarm` push; and each push's room counted, so an open board re-reads. */
object Swarms {
    var all by mutableStateOf<List<DSwarm>>(emptyList()); private set
    var ticks by mutableStateOf<Map<String, Int>>(emptyMap()); private set
    /** where a new swarm's member may run (`swarm.list`'s `machines`: This machine, then each linked one; empty with none linked) */
    var places by mutableStateOf<List<DSwarmPlace>>(emptyList()); private set
    internal var rawJson: JSONArray? = null; private set
    private var due = false
    private val held = HeldReply()
    fun on() = DataClient.has("swarm")
    fun reset() { rawJson = null; all = emptyList(); ticks = emptyMap(); places = emptyList() }
    internal fun restore(a: JSONArray?) { rawJson = a; all = a.objs(SwarmParse::swarm) }
    suspend fun load() {
        if (on()) runCatching { DataClient.callHeld(held, "swarm.list", JSONObject()) }.onSuccess {
            val next = SwarmParse.list(it)
            val changed = next != all
            rawJson = it.optJSONArray("swarms")
            all = next
            places = SwarmParse.places(it)
            if (changed) DataClient.scheduleSave()
        }
    }
    fun pushed(room: String) {
        ticks = ticks + (room to (ticks[room] ?: 0) + 1)
        if (due) return; due = true
        DataClient.scope.launch { kotlinx.coroutines.delay(400); due = false; load() }
    }
    fun isSwarm(room: String) = all.any { it.id == room }
    suspend fun get(room: String, since: String): DSwarmBoard = SwarmParse.board(DataClient.call("swarm.get", JSONObject().put("room", room).also { if (since.isNotEmpty()) it.put("since", since) }))
    suspend fun post(room: String, text: String, images: List<ByteArray> = emptyList()) = DataClient.roomPost(room, text, images, swarm = true)
    suspend fun act(room: String, action: String, thread: String = "", pick: DSwarmPick? = null) {
        val p = JSONObject().put("room", room).put("action", action)
        if (thread.isNotEmpty()) p.put("thread", thread)
        pick?.json()?.let { j -> j.keys().forEach { k -> p.put(k, j.get(k)) } }
        DataClient.call("swarm.act", p); load()
    }
    suspend fun create(project: String, topic: String, goal: String, seed: String, members: List<DSwarmPick>): String {
        val p = JSONObject().put("project", project).put("topic", topic.trim()).put("members", JSONArray(members.map { it.json() }))
        if (goal.isNotBlank()) p.put("goal", goal.trim()); if (seed.isNotBlank()) p.put("seed", seed.trim())
        val r = DataClient.call("swarm.create", p); load(); return r.optString("room")
    }
    suspend fun models() = SwarmParse.models(DataClient.call("models.list"))
}

private fun hex(s: String, or: Color): Color = runCatching { Color(android.graphics.Color.parseColor(s)) }.getOrDefault(or)
internal fun swarmState(state: String) = when (state) { "active" -> Msg.android_swarm_state_active; "paused" -> Msg.android_swarm_state_paused; "stopped" -> Msg.android_swarm_state_stopped; "done" -> Msg.android_swarm_state_done; else -> state }
private fun swarmReason(r: String) = when (r) { "circular" -> Msg.android_swarm_reason_circular; "idle" -> Msg.android_swarm_reason_idle; "budget" -> Msg.android_swarm_reason_budget; "person" -> Msg.android_swarm_reason_person; "chatter" -> Msg.android_swarm_reason_chatter; else -> r }
private fun swarmTag(t: String) = when (t) { "idea" -> Msg.android_swarm_tag_idea; "critique" -> Msg.android_swarm_tag_critique; "claim" -> Msg.android_swarm_tag_claim; "done" -> Msg.android_swarm_tag_done; "question" -> Msg.android_swarm_tag_question; "synthesis" -> Msg.android_swarm_tag_synthesis; else -> t }
private fun swarmAct(a: String) = when (a) { "pause" -> Msg.android_swarm_pause; "resume" -> Msg.android_swarm_resume; else -> Msg.android_swarm_stop }
@Composable private fun memberDot(state: String) = when (state) { "working" -> dok; "waiting", "reconnecting", "connecting" -> dwarn; "failed", "offline" -> dcs.error; else -> dfaint }
/** The badge of a member that runs on another machine (`@Desk`), after its name on its chip, its posts and its claims; nothing for a member here.
 *  `off`: its machine does not answer. */
@Composable
private fun MachineBadge(machine: String, off: Boolean = false) {
    val b = SwarmUi.badge(machine) ?: return
    Spacer(Modifier.width(6.dp))
    DMono(streamed(b), if (off) dwarn else dcs.onSurfaceVariant, 10, Modifier.border(BorderStroke(1.dp, if (off) dwarn else dcs.outlineVariant), dShape).padding(horizontal = 4.dp, vertical = 1.dp).testTag("swarm.machine.$machine"))
}
@Composable private fun stateDot(state: String) = when (state) { "active" -> dok; "paused" -> dwarn; else -> dfaint }

/** A project's swarm in its list: one row, its name, state and member count. */
@Composable
fun SwarmRow(s: DSwarm, open: () -> Unit) {
    Row(Modifier.fillMaxWidth().height(40.dp).clickable(onClick = open).padding(start = 34.dp, end = 12.dp).testTag("swarm.row.${s.id}"), verticalAlignment = Alignment.CenterVertically) {
        DDot(stateDot(s.state), 7); Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text(streamed(s.name), color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp, maxLines = 1)
            // one across machines says where, in the hub's line ("2 on Desk", "home: Bench · offline")
            if (s.spans.isNotEmpty()) DMono(streamed(s.spans), dfaint, 10, Modifier.testTag("swarm.row.spans.${s.id}"))
        }
        DMono(swarmState(s.state) + " · " + Msg.android_swarm_members(s.members), dfaint, 11)
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SwarmScreen(room: String, back: () -> Unit, openProject: (DSecRow) -> Unit = {}, openThread: (String) -> Unit) {
    // a swarm's room has a terminal of its own (`room:<id>`, in the swarm's project folder), for its Run in terminal too
    val ct = rememberChatTerm(RunInTerminal.roomKey(room))
    CompositionLocalProvider(LocalChatTerm provides ct) { SwarmBody(room, back, openProject, openThread, ct) }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SwarmBody(room: String, back: () -> Unit, openProject: (DSecRow) -> Unit, openThread: (String) -> Unit, chatTerm: ChatTerm?) {
    val scope = rememberCoroutineScope()
    var board by remember(room) { mutableStateOf<DSwarmBoard?>(null) }
    var err by remember(room) { mutableStateOf("") }
    var retry by remember(room) { mutableIntStateOf(0) }
    var stopping by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<DSwarmMember?>(null) }
    suspend fun read(full: Boolean) {
        val since = if (full) "" else SwarmUi.since(board)
        try { board = SwarmUi.merge(board, Swarms.get(room, since), since); err = "" }
        catch (e: kotlinx.coroutines.CancellationException) { throw e }
        catch (e: Exception) { err = e.message.orEmpty().ifBlank { Msg.android_failed_generic } }
    }
    // the first read whole, again whole on each reconnect; a `swarm` push for this room reads what is newer than the newest post shown
    LaunchedEffect(room, DataClient.conn, retry) { if (DataClient.conn == DataClient.Conn.ONLINE) { err = ""; read(true) } }
    val tick = Swarms.ticks[room] ?: 0
    LaunchedEffect(room, tick) { if (tick > 0 && board != null) read(false) }
    val b = board
    val name = b?.room?.name ?: Swarms.all.firstOrNull { it.id == room }?.name ?: ""
    val projTarget = b?.room?.project?.takeIf { it.isNotEmpty() }?.let { pid ->
        projectBreadcrumbTarget(
            projectId = pid,
            projects = DataClient.projects,
            sections = DataClient.sections,
            hasSections = DataClient.has("sections"),
        )
    }
    Column(Modifier.fillMaxSize().testTag("swarm.screen")) {
        DBar(
            name,
            back,
            subtitle = projTarget?.title,
            onSubtitleClick = projTarget?.let { target -> { openProject(target.toSecRow()) } },
            subtitleTag = "swarm.project",
        ) {
            ChatTermButton(chatTerm)
            if (b != null && !SwarmUi.ended(b.room.state) && b.members.count { it.state != "removed" } < SwarmUi.MAX)
                IconButton(onClick = { adding = true }, modifier = Modifier.testTag("swarm.add")) { Icon(Icons.Default.PersonAdd, Msg.android_swarm_member_add, tint = dcs.onSurfaceVariant) }
        }
        if (b == null && err.isNotEmpty()) {
            DMono(Tr.t(err), dcs.error, 12, Modifier.padding(14.dp), lines = 4)
            DBtn(Msg.tools_retry, false, DataClient.conn == DataClient.Conn.ONLINE) { retry++ }
            return@Column
        }
        if (b == null) { DMono(Msg.viewer_loading, dfaint, 12, Modifier.padding(14.dp)); return@Column }
        // the members: colour, name, state; a tap opens the member's thread, a long press offers Remove
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 10.dp, vertical = 8.dp).testTag("swarm.members"), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            b.members.forEach { m ->
                val on = SwarmUi.opens(m)
                Row(Modifier.clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).alpha(if (m.state == "removed") .45f else 1f)
                    .combinedClickable(enabled = on, onClick = { openThread(m.thread) }, onLongClick = { if (!SwarmUi.ended(b.room.state)) removing = m })
                    .height(32.dp).padding(horizontal = 8.dp).testTag("swarm.member.${m.name}"), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(width = 3.dp, height = 16.dp).background(hex(m.color, dcs.primary))); Spacer(Modifier.width(6.dp))
                    DMono(m.name, dcs.onSurface, 12); MachineBadge(m.machine, m.reachSay.isNotEmpty())
                    if (m.reachSay.isNotEmpty()) { Spacer(Modifier.width(6.dp)); DMono(streamed(m.reachSay), dwarn, 10) }
                    Spacer(Modifier.width(6.dp)); DDot(memberDot(m.state), 6)
                }
            }
        }
        // a swarm across machines: where it runs and how each machine answers, then what is wrong or was just put right, in the hub's words; both
        // lines wrap, a long machine name is never cut
        b.room.sync?.let { sync ->
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 8.dp).testTag("swarm.sync")) {
                Box(Modifier.padding(top = 4.dp)) { DDot(when (sync.state) { "live" -> dok; "reconnecting" -> dwarn; else -> dcs.error }, 7) }; Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f)) {
                    DMono(streamed(sync.title), dcs.onSurfaceVariant, 11, Modifier.testTag("swarm.sync.title"), lines = 4)
                    if (sync.say.isNotEmpty()) DMono(streamed(sync.say), when (sync.tone) { "warn" -> dwarn; "ok" -> dok; else -> dcs.onSurfaceVariant }, 11, Modifier.testTag("swarm.sync.say"), lines = 6)
                }
            }
        }
        // the goal and the state, with what the person can do to it
        Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 8.dp)) {
            if (b.room.goal.isNotEmpty()) Text(streamed(b.room.goal), color = dcs.onSurface, fontSize = 13.sp, modifier = Modifier.testTag("swarm.goal"))
            Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                DDot(stateDot(b.room.state), 7); Spacer(Modifier.width(8.dp))
                DMono(swarmState(b.room.state) + (if (b.room.state == "paused" && b.room.reason.isNotEmpty()) " · " + swarmReason(b.room.reason) else ""), dcs.onSurfaceVariant, 12, Modifier.weight(1f).testTag("swarm.state"))
                SwarmUi.controls(b.room.state).forEach { a ->
                    Spacer(Modifier.width(6.dp))
                    DBtn(swarmAct(a), false, true, Modifier.testTag("swarm.act.$a"), danger = a == "stop") {
                        if (a == "stop") stopping = true else scope.launch { try { Swarms.act(room, a); read(false) } catch (e: Exception) { err = e.message ?: "" } }
                    }
                }
            }
            if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 11, Modifier.padding(top = 4.dp), lines = 3)
        }
        DLine()
        // the board, one feed, oldest first
        val list = chatList(room)
        LazyColumn(Modifier.weight(1f).fillMaxWidth().testTag("swarm.board"), state = list, contentPadding = PaddingValues(vertical = 6.dp)) {
            if (b.posts.isEmpty()) item("none") { DMono(Msg.android_swarm_none, dfaint, 12, Modifier.padding(14.dp)) }
            items(b.posts, key = { it.id }) { p -> SwarmPost(p, b.claims, authorOff = SwarmUi.off(p, b.members), allowRelativePaths = b.room.project.isNotEmpty(), project = b.room.project) }
        }
        ChatFooter(room, list, b.posts, "swarm") { it.id }
        if (!SwarmUi.ended(b.room.state)) {
            DLine()
            RoomComposer(room, "swarm", Msg.android_swarm_post_hint, { text, images -> Swarms.post(room, text, images) }) { read(false) }
        }
    }
    if (stopping) ActionSheet(Msg.android_swarm_stop_ask(name), listOf(Msg.android_swarm_stop_yes to { scope.launch { try { Swarms.act(room, "stop"); read(false) } catch (e: Exception) { err = e.message ?: "" } }; Unit }, Msg.android_swarm_keep to {})) { stopping = false }
    // (one elsewhere: the sheet is headed by the hub's sentence of it: its machine, the link's state, when it was last heard)
    removing?.let { m -> ActionSheet(m.about.ifEmpty { m.name }, listOf(Msg.android_swarm_remove_member(m.name) to { scope.launch { try { Swarms.act(room, "remove", m.thread); read(false) } catch (e: Exception) { err = e.message ?: "" } }; Unit })) { removing = null } }
    if (adding) AddMemberDialog(b?.room?.places ?: emptyList(), { adding = false }) { pick -> adding = false; scope.launch { try { Swarms.act(room, "add", pick = pick); read(false) } catch (e: Exception) { err = e.message ?: "" } } }
}

@Composable
internal fun RoomComposer(room: String, tag: String, hint: String, send: suspend (String, List<ByteArray>) -> Unit, refresh: suspend () -> Unit) = key(room) {
    val scope = rememberCoroutineScope()
    val box = remember { DataClient.box("room/$room") }
    var draft by remember { mutableStateOf(DataClient.draft(box)) }
    var notice by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    var preparing by remember { mutableIntStateOf(0) }
    val pending = remember { mutableStateListOf<ByteArray>() }
    if (notice.isNotEmpty()) DMono(notice, dcs.error, 12, Modifier.padding(8.dp))
    PendingPics(pending, tag)
    Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.Bottom) {
        if (pending.size < 4) PhotoTools(pending, { notice = it }, tag, trackJob = { job ->
            preparing++
            job.invokeOnCompletion { scope.launch { preparing-- } }
        })
        Box(Modifier.weight(1f)) { DField(draft, { draft = it; DataClient.setDraft(box, it) }, hint, Modifier.testTag("$tag.composer"), 4, dcs.primary) }
        Spacer(Modifier.width(8.dp))
        DBtn(Msg.android_post, true, !sending && preparing == 0 && SwarmUi.canPost(draft, pending.size), Modifier.testTag("$tag.post")) {
            val text = draft
            val images = pending.toList()
            sending = true
            notice = ""
            scope.launch {
                try {
                    send(text.trim(), images)
                    if (draft == text) draft = ""
                    DataClient.boxSent(box, text)
                    pending.removeAll(images.toSet())
                    refresh()
                } catch (e: Exception) { notice = e.message ?: Msg.android_picture_bad }
                finally { sending = false }
            }
        }
    }
}

/** One post: its member's colour, its tags, a claim's files (a waiting one marked), a guard's post grey, a held one dimmed, a synthesis in a box of its own. */
@Composable
private fun SwarmPost(p: DSwarmPost, claims: List<DSwarmClaim>, authorOff: Boolean = false, allowRelativePaths: Boolean = false, project: String = "") {
    val syn = SwarmUi.synthesis(p)
    // a swarm across machines words the claim itself (whose it is, whom it waits for, a holder out of reach); one machine's shows only a wait
    val claimLine = SwarmUi.claimLine(p, claims)
    if (SwarmUi.isUserBubble(p)) {
        Column(
            Modifier.fillMaxWidth().padding(start = 32.dp, end = 12.dp, top = 6.dp, bottom = 6.dp)
                .alpha(if (SwarmUi.dimmed(p)) .5f else 1f)
                .testTag("swarm.post.${p.id}"),
            horizontalAlignment = Alignment.End
        ) {
            Column(
                Modifier.clip(dShapeCard).background(dcs.surfaceContainerHigh)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                    .padding(horizontal = 10.dp, vertical = 8.dp)
            ) {
                MdText(p.text, links = p.links, images = p.images, thread = null, copy = CopyLookup.of(p.copy, DataClient.has("copy")), allowRelativePaths = allowRelativePaths, fillWidth = false, project = project)
                p.images.forEach { Spacer(Modifier.height(6.dp)); PicByReply(p.id, it, 240) }
                if (p.files.isNotEmpty()) {
                    val mark = SwarmUi.claim(p, claims)
                    Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        p.files.forEach { f ->
                            Row(Modifier.border(BorderStroke(1.dp, if (mark == "waiting") dwarn else dcs.outlineVariant), dShape).padding(horizontal = 6.dp, vertical = 2.dp).testTag("swarm.file"), verticalAlignment = Alignment.CenterVertically) {
                                DMono(f, if (mark.isEmpty()) dfaint else dcs.onSurface, 11)
                                if (mark == "waiting" && claimLine == null) { Spacer(Modifier.width(6.dp)); DMono(Msg.android_swarm_waiting, dwarn, 10, Modifier.testTag("swarm.waiting"), bold = true) }
                            }
                        }
                        claimLine?.let { (line, off) -> DMono(streamed(line), if (off || mark == "waiting") dwarn else dcs.onSurfaceVariant, 10, Modifier.testTag("swarm.claim.line"), lines = 4) }
                    }
                }
            }
            Row(Modifier.padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                SwarmUi.labels(p).forEach { t -> DMono(swarmTag(t).uppercase(), dcs.onSurfaceVariant, 9, Modifier.border(BorderStroke(1.dp, dcs.outlineVariant), CircleShape).padding(horizontal = 6.dp, vertical = 1.dp)) }
                if (p.held.isNotEmpty() && !p.guard) DMono(Msg.android_swarm_held(Tr.t(p.held)), dfaint, 10)
                if (p.pending && p.pendingSay.isNotEmpty()) DMono(p.pendingSay, dwarn, 10, Modifier.testTag("swarm.post.pending"))
                if (p.text.isNotBlank()) CopyButton(p.text, word = true, tag = "swarm.post.copy", size = 12)
                DMono(dAgo(p.at), dfaint, 10)
            }
        }
        return
    }
    val bar = if (p.guard) Color.Transparent else hex(p.color, dcs.primary)
    val outer = if (syn) Modifier.padding(horizontal = 10.dp, vertical = 10.dp).clip(dShapeCard).border(BorderStroke(1.dp, dcs.primary), dShapeCard).background(dcs.surfaceContainerHigh).padding(10.dp) else Modifier.padding(horizontal = 12.dp, vertical = 5.dp)
    Column(Modifier.fillMaxWidth().then(outer).alpha(if (SwarmUi.dimmed(p)) .5f else 1f).testTag(if (syn) "swarm.synthesis" else if (p.guard) "swarm.guard" else "swarm.post.${p.id}")) {
        if (syn) DMono(Msg.android_swarm_tag_synthesis.uppercase(), dcs.primary, 11, Modifier.padding(bottom = 6.dp), bold = true)
        Row(Modifier.height(IntrinsicSize.Min)) {
            if (!syn) { Box(Modifier.width(3.dp).fillMaxHeight().background(bar)); Spacer(Modifier.width(8.dp)) }
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    DMono(p.from.ifEmpty { Msg.android_you }, if (p.guard) dfaint else bar, 11, bold = !p.guard)
                    if (!p.guard) MachineBadge(p.machine, authorOff)
                    SwarmUi.labels(p).forEach { t -> Spacer(Modifier.width(6.dp)); DMono(swarmTag(t).uppercase(), dcs.onSurfaceVariant, 9, Modifier.border(BorderStroke(1.dp, dcs.outlineVariant), CircleShape).padding(horizontal = 6.dp, vertical = 1.dp)) }
                    Spacer(Modifier.weight(1f)); DMono(dAgo(p.at), dfaint, 10)
                }
                if (p.guard) SelectionContainer { Text(streamed(p.text), color = dfaint, fontFamily = BpMono, fontSize = 12.sp) }
                else {
                    MdText(p.text, links = p.links, images = p.images, thread = p.thread.ifEmpty { null }, copy = CopyLookup.of(p.copy, DataClient.has("copy")), allowRelativePaths = allowRelativePaths, project = project)
                    p.images.forEach { Spacer(Modifier.height(6.dp)); PicByReply(p.id, it, 240) }
                }
                if (p.files.isNotEmpty()) {
                    val mark = SwarmUi.claim(p, claims)
                    Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        p.files.forEach { f ->
                            Row(Modifier.border(BorderStroke(1.dp, if (mark == "waiting") dwarn else dcs.outlineVariant), dShape).padding(horizontal = 6.dp, vertical = 2.dp).testTag("swarm.file"), verticalAlignment = Alignment.CenterVertically) {
                                DMono(f, if (mark.isEmpty()) dfaint else dcs.onSurface, 11)
                                if (mark == "waiting" && claimLine == null) { Spacer(Modifier.width(6.dp)); DMono(Msg.android_swarm_waiting, dwarn, 10, Modifier.testTag("swarm.waiting"), bold = true) }
                            }
                        }
                        claimLine?.let { (line, off) -> DMono(streamed(line), if (off || mark == "waiting") dwarn else dcs.onSurfaceVariant, 10, Modifier.testTag("swarm.claim.line"), lines = 4) }
                    }
                }
                if (p.held.isNotEmpty() && !p.guard) DMono(Msg.android_swarm_held(Tr.t(p.held)), dfaint, 10, Modifier.padding(top = 2.dp))
                if (p.pending && p.pendingSay.isNotEmpty()) DMono(p.pendingSay, dwarn, 10, Modifier.padding(top = 2.dp).testTag("swarm.post.pending"))
            }
        }
    }
}

/** A provider and a model from `models.list`, and a role: one member of a swarm. */
@Composable
private fun MemberPickRow(n: Int, pick: DSwarmPick, models: List<Pair<String, List<DModel>>>, change: (DSwarmPick) -> Unit, remove: (() -> Unit)?, places: List<DSwarmPlace> = emptyList()) {
    var prov by remember { mutableStateOf(false) }
    var where by remember { mutableStateOf(false) }
    var mod by remember { mutableStateOf(false) }
    val choices = models.firstOrNull { it.first == pick.provider }?.second ?: emptyList()
    Column(Modifier.fillMaxWidth().border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(8.dp).testTag("swarm.new.member.$n"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            DMono(Msg.android_swarm_member_n(n), dfaint, 11, Modifier.weight(1f))
            if (remove != null) Box(Modifier.size(28.dp).clickable(onClick = remove).testTag("swarm.new.remove.$n"), contentAlignment = Alignment.Center) { Icon(Icons.Default.Close, Msg.common_remove, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)) }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.weight(1f)) {
                ModelChip(pick.provider.ifEmpty { Msg.android_swarm_provider }, "swarm.new.provider.$n", Modifier.fillMaxWidth(), provider = pick.provider) { prov = true }
                DropdownMenu(prov, { prov = false }) {
                    models.forEach { (p, l) -> DropdownMenuItem({
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            ProviderMark(p, 14.dp)
                            Text(streamed(p), fontFamily = BpMono, color = if (l.isEmpty() || l.any { it.ok }) dcs.onSurface else dfaint)
                        }
                    }, { prov = false; change(pick.copy(provider = p, model = "")) }, Modifier.testTag("swarm.pick.provider.$p")) }
                }
            }
            Box(Modifier.weight(1f)) {
                ModelChip(choices.firstOrNull { it.value == pick.model }?.value ?: Msg.common_default, "swarm.new.model.$n", Modifier.fillMaxWidth()) { mod = true }
                if (choices.size <= 8) {
                    DropdownMenu(mod, { mod = false }) {
                        DropdownMenuItem({ Text(Msg.common_default, fontFamily = BpUi) }, { mod = false; change(pick.copy(model = "")) }, Modifier.testTag("swarm.pick.model.default"))
                        choices.forEach { c -> DropdownMenuItem({ Column { Text(streamed(Tr.t(c.label)), fontFamily = BpMono, color = if (c.ok) dcs.onSurface else dfaint); if (!c.ok && c.why.isNotEmpty()) DMono(Tr.t(c.why), dfaint, 10) } },
                            { mod = false; change(pick.copy(model = c.value)) }, Modifier.testTag("swarm.pick.model.${c.value}"), enabled = c.ok) }
                    }
                }
            }
        }
        if (mod && choices.size > 8) {
            SwarmModelSheet(choices, pick.model, onPick = { mod = false; change(pick.copy(model = it)) }, close = { mod = false })
        }
        // where it runs (the hub's places; none linked: no choice is shown); one that does not answer says so and cannot be picked
        if (places.isNotEmpty()) Box(Modifier.fillMaxWidth()) {
            ModelChip(SwarmUi.placeLabel(pick.machine, places), "swarm.new.machine.$n", Modifier.fillMaxWidth()) { where = true }
            DropdownMenu(where, { where = false }) {
                places.forEach { pl -> DropdownMenuItem({ Text(streamed(SwarmUi.placeLabel(pl)), fontFamily = BpMono, color = if (pl.ok) dcs.onSurface else dfaint) },
                    { where = false; change(pick.copy(machine = pl.value)) }, Modifier.testTag("swarm.pick.machine.${pl.value.ifEmpty { "here" }}"), enabled = pl.ok) }
            }
        }
        DField(pick.role, { change(pick.copy(role = it)) }, Msg.android_swarm_role, Modifier.testTag("swarm.new.role.$n"))
    }
}

/** Searchable model picker sheet for swarm members when a provider exposes a large model catalog. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SwarmModelSheet(choices: List<DModel>, selected: String, onPick: (String) -> Unit, close: () -> Unit) {
    var query by remember { mutableStateOf("") }
    val filtered = remember(choices, query) { ModelFilter.filterModels(choices, query) }
    val showDefault = remember(query) { ModelFilter.matches(query, "default", Msg.common_default) }
    ModalBottomSheet(onDismissRequest = close, shape = dShapeSheet, containerColor = dcs.surfaceVariant, dragHandle = null, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(.85f)) {
            Row(Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                DMono(Msg.android_swarm_model, dcs.onSurface, 13, Modifier.weight(1f), bold = true)
                DText(Msg.android_done, dcs.primary, 14, Modifier.clip(dShape).clickable(onClick = close).padding(8.dp), bold = true, lines = 1)
            }
            DLine()
            DField(query, { query = it }, Msg.gpui_search_models, Modifier.padding(horizontal = 14.dp, vertical = 6.dp).testTag("swarm.pick.model.search"), single = true)
            DLine()
            LazyColumn(Modifier.fillMaxWidth().weight(1f), contentPadding = PaddingValues(bottom = 16.dp)) {
                if (showDefault) {
                    item(key = "__default__") {
                        Row(Modifier.fillMaxWidth().background(if (selected.isEmpty()) dcs.surfaceContainerHigh else Color.Transparent).clickable { onPick("") }.heightIn(min = 44.dp).padding(horizontal = 14.dp, vertical = 6.dp).testTag("swarm.pick.model.default"), verticalAlignment = Alignment.CenterVertically) {
                            DMono(if (selected.isEmpty()) "✓" else "", dcs.primary, 13, Modifier.width(24.dp))
                            Text(Msg.common_default, color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp)
                        }
                    }
                }
                itemsIndexed(filtered, key = { idx, c -> "$idx:${c.value}" }) { _, c ->
                    Row(Modifier.fillMaxWidth().background(if (c.value == selected) dcs.surfaceContainerHigh else Color.Transparent).clickable(enabled = c.ok) { onPick(c.value) }.heightIn(min = 44.dp).padding(horizontal = 14.dp, vertical = 6.dp).testTag("swarm.pick.model.${c.value}"), verticalAlignment = Alignment.CenterVertically) {
                        DMono(if (c.value == selected) "✓" else "", dcs.primary, 13, Modifier.width(24.dp))
                        Column {
                            Text(streamed(Tr.t(c.label)), color = if (c.ok) dcs.onSurface else dfaint, fontFamily = BpMono, fontSize = 13.sp)
                            if (c.label != c.value) DMono(streamed(c.value), dfaint, 11)
                            if (!c.ok && c.why.isNotEmpty()) DMono(Tr.t(c.why), dfaint, 11)
                        }
                    }
                }
                if (!showDefault && filtered.isEmpty()) {
                    item(key = "__empty__") {
                        DMono(Msg.gpui_nothing_matches, dfaint, 12, Modifier.padding(horizontal = 14.dp, vertical = 12.dp))
                    }
                }
            }
        }
    }
}

@Composable
private fun SwarmModels(into: (List<Pair<String, List<DModel>>>) -> Unit) {
    var error by remember { mutableStateOf("") }
    var retry by remember { mutableIntStateOf(0) }
    LaunchedEffect(retry) {
        error = ""
        try { into(Swarms.models()) }
        catch (e: kotlinx.coroutines.CancellationException) { throw e }
        catch (e: Exception) { error = e.message.orEmpty().ifBlank { Msg.android_failed_generic } }
    }
    if (error.isNotEmpty()) {
        DMono(Tr.t(error), dcs.error, 12, lines = 3)
        DBtn(Msg.tools_retry, false) { retry++ }
    }
}

/** New swarm, from a project: topic, goal, seed and 2 to 128 members; Start sends `swarm.create` and opens the swarm. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewSwarmSheet(project: String, close: () -> Unit, created: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var topic by remember { mutableStateOf("") }
    var goal by remember { mutableStateOf("") }
    var seed by remember { mutableStateOf("") }
    var models by remember { mutableStateOf<List<Pair<String, List<DModel>>>>(emptyList()) }
    var members by remember { mutableStateOf<List<DSwarmPick>>(emptyList()) }
    var busy by remember { mutableStateOf(false) }
    var err by remember { mutableStateOf("") }
    LaunchedEffect(Unit) { Swarms.load() }   // where a member may run, as the machines answer now
    val title = DataClient.projects.firstOrNull { it.id == project }?.title ?: ""
    ModalBottomSheet(onDismissRequest = close, shape = dShapeSheet, containerColor = dcs.surfaceVariant, dragHandle = null, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(.92f).testTag("swarm.new")) {
            Row(Modifier.fillMaxWidth().height(48.dp).padding(horizontal = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                DMono(Msg.android_swarm_new + (if (title.isNotEmpty()) " · $title" else ""), dcs.onSurface, 13, Modifier.weight(1f), bold = true)
                DBtn(if (busy) Msg.state_starting else Msg.android_start, true, !busy && SwarmUi.canCreate(topic, members), Modifier.testTag("swarm.new.start")) {
                    busy = true; err = ""
                    scope.launch { try { val r = Swarms.create(project, topic, goal, seed, members); close(); if (r.isNotEmpty()) created(r) } catch (e: Exception) { err = e.message ?: ""; busy = false } }
                }
            }
            DLine()
            Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState()).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (err.isNotEmpty()) DMono(Tr.t(err), dcs.error, 12, Modifier.testTag("swarm.new.error"), lines = 4)
                SwarmModels { models = it; if (members.isEmpty()) members = List(SwarmUi.MIN) { _ -> SwarmUi.firstPick(it) } }
                DField(topic, { topic = it }, Msg.android_swarm_topic, Modifier.testTag("swarm.new.topic"))
                DField(goal, { goal = it }, Msg.android_swarm_goal, Modifier.testTag("swarm.new.goal"), 3)
                DField(seed, { seed = it }, Msg.android_swarm_seed, Modifier.heightIn(min = 90.dp).testTag("swarm.new.seed"), 8)
                members.forEachIndexed { i, m ->
                    MemberPickRow(i + 1, m, models, { n -> members = members.toMutableList().also { it[i] = n } }, if (members.size > SwarmUi.MIN) ({ members = members.filterIndexed { j, _ -> j != i } }) else null, Swarms.places)
                }
                if (members.size < SwarmUi.MAX) DBtn(Msg.android_swarm_member_add, false, models.isNotEmpty(), Modifier.testTag("swarm.new.add")) { members = members + (members.lastOrNull()?.copy(role = "") ?: SwarmUi.firstPick(models)) }
            }
        }
    }
}

/** Add member, on the swarm screen: one member row and Add. */
@Composable
private fun AddMemberDialog(places: List<DSwarmPlace>, close: () -> Unit, add: (DSwarmPick) -> Unit) {
    var models by remember { mutableStateOf<List<Pair<String, List<DModel>>>>(emptyList()) }
    var pick by remember { mutableStateOf<DSwarmPick?>(null) }
    Dialog(onDismissRequest = close) {
        Column(Modifier.fillMaxWidth().clip(dShapeDialog).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeDialog).padding(12.dp).testTag("swarm.addsheet"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            DMono(Msg.android_swarm_member_add, dcs.onSurfaceVariant, 11)
            SwarmModels { models = it; if (pick == null) pick = SwarmUi.firstPick(it) }
            pick?.let { p -> MemberPickRow(1, p, models, { pick = it }, null, places) }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                DBtn(Msg.android_swarm_member_add, true, pick != null, Modifier.testTag("swarm.add.ok")) { pick?.let(add) }
                DBtn(Msg.common_cancel, false, onClick = close)
            }
        }
    }
}
