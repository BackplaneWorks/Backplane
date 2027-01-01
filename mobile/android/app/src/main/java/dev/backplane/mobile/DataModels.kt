package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

// docs/PHONE-DATA.md (data/1): the plain data the hub sends, as typed values. Parsing is forgiving: a missing field is empty, an extra one ignored.
private fun JSONObject.str(k: String): String = if (isNull(k)) "" else optString(k, "")
private fun JSONObject.lng(k: String): Long = optLong(k, 0L)
private fun <T> JSONArray?.list(f: (JSONObject) -> T): List<T> = if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it)?.let(f) }

data class DOption(val id: String, val label: String, val description: String = "", val authAction: String = "")
data class DTool(val name: String, val summary: String, val state: String, val sub: String = "", val result: String = "") // sub: an Agent call's subagent (feature subview); result: a subagent's tool result
data class DAsk(val id: String, val state: String, val question: String, val options: List<DOption>, val answered: String?, val kind: String = "", val revise: Boolean = false, val head: String = "", val multi: Boolean = false, val allowOther: Boolean = false, val authAction: String = "", val authServer: String = "") {
    val open get() = state == "open"
    /** A question that can be closed with no answer (`ask.answer` with ""): a sign-in card has its own Cancel, an approval its Deny, a plan its Dismiss. */
    val dismissable get() = open && kind == "input" && authServer.isEmpty()
}
data class DPlanMode(
    val phase: String = "off",
    val interaction: String = "default",
    val once: Boolean = false,
    val scope: String = "off",
    val label: String = "",
    val pending: Boolean = false,
    val executing: Boolean = false,
) {
    val isActive: Boolean get() = phase.isNotEmpty() && phase != "off"
}
enum class PlanModeTarget { OFF, ONCE, ALWAYS }
fun parsePlanMode(o: JSONObject?): DPlanMode? = o?.let {
    DPlanMode(
        phase = it.optString("phase", "off").ifEmpty { "off" },
        interaction = it.optString("interaction", "default").ifEmpty { "default" },
        once = it.optBoolean("once", false),
        scope = it.optString("scope", "off").ifEmpty { "off" },
        label = it.optString("label", ""),
        pending = it.optBoolean("pending", false),
        executing = it.optBoolean("executing", false),
    )
}
fun planModeJson(m: DPlanMode?): Any = if (m == null) JSONObject.NULL else JSONObject()
    .put("phase", m.phase)
    .put("interaction", m.interaction)
    .put("once", m.once)
    .put("scope", m.scope)
    .put("label", m.label)
    .put("pending", m.pending)
    .put("executing", m.executing)
fun effectivePlanMode(t: DThread?): DPlanMode? = when {
    t == null -> null
    t.planMode != null -> t.planMode
    t.provider == "claude" -> DPlanMode()
    else -> null
}
fun nextPlanModeCycle(m: DPlanMode): PlanModeTarget = when (m.phase) {
    "off", "" -> PlanModeTarget.ONCE
    "armed", "planning" -> if (m.scope == "once") PlanModeTarget.ALWAYS else PlanModeTarget.OFF
    else -> PlanModeTarget.OFF
}
data class DAttachment(val id: String, val name: String, val mime: String, val bytes: Long)
data class DEntry(
    val id: String, val kind: String, val text: String, val at: Long, val clientId: String? = null, val replaces: String? = null,
    val live: Boolean = false, val tool: DTool? = null, val ask: DAsk? = null, val attachments: List<DAttachment> = emptyList(),
    val sending: Boolean = false, val failed: Boolean = false,
    val localImages: List<ByteArray> = emptyList(), // phone-only: the pictures of a message this phone is sending
    val attached: List<DAttachedFile> = emptyList(), // the files (not pictures) a person's message carries (data/1 `attached`): chips under the bubble
    val label: String = "", // a design step: what changed; a note: its name
    val agentOnly: Boolean = false, // a message only the agent reads (data/1 `agentOnly`): never shown
    val tone: String = "",  // a note: error, info…
    val folds: Boolean = false, // a note that is a thought (data/1 `folds`): drawn folded to its first line, a tap opens the whole of it
    val card: String = "", // a note drawn as a card (data/1 `card`): "review", the person's code review from the Diff page; "" (an older hub, any other note): a line
    val term: DTermRef? = null, // a chat terminal (feature `terms`, kind "term"): its card
    val handoff: DHandoff? = null, // a `/give` received (kind "handoff"): its card
    val push: DPush? = null, // mailroom push notification card (data/1 `push`)
    val launched: List<DLaunchedThread> = emptyList(), // threads kicked off by `thread_launch` in this turn (data/1 `launched`)
    val replyTo: DReplyTo? = null, // what a message answers (data/1 `replyTo`), a person's reply or a bot's: the chip over it
    val voice: DVoiceMark? = null, // spoken (data/1 `voice`): the mic on the bubble, the engine and its confidence
    val copy: List<CopyPiece>? = null, // what of a reply or a notice is to copy (feature `copy`, data/1 `copy`); null: the hub said nothing
    val restore: DRestore? = null, // the person's message: the snapshot before the turn it started (data/1 `restore`): Restore to before this
    val h: String = "", // content hash for thread.open / sub.d resume (docs/PHONE-DATA.md, Phase 1)
    val queued: Boolean = false, // queued for an away home machine (docs/PHONE-DATA.md, The home)
    val files: List<DFileLink> = emptyList(), // the files a reply names that the hub serves (feature `fileLinks`): a tap on one downloads it (FileFetch.kt)
    val images: List<String> = emptyList(), // the images a reply names (feature `replyImages`): drawn inline, fetched via `message.image`
    val replyParam: Map<String, String>? = null, // phone-only: the `replyTo {id, text}` a message this phone is sending carries (feature `reply`), for Retry
    val refs: List<DPillRef> = emptyList(), // the person's message: its reference words as the hub resolved them (data/1 `refs`): each a pill in the word's place
    val links: List<DNamedLink> = emptyList(), // what the hub calls the Backplane references of the text (data/1 `links`): shown in the id's place (RefLinks.kt)
    val imageEntry: String = "", // what `message.image` is asked with for a message of a linked machine; "": its id
    val replyAlso: List<DReplyTo> = emptyList(), // the others a bot's message answers (data/1 `replyAlso`), a chip each
) {
    /** What the message answers, the first and then the others. */
    val answers: List<DReplyTo> get() = listOfNotNull(replyTo) + replyAlso
}
/** A thread kicked off by `thread_launch` during a turn (data/1 `launched`), shown as a compact clickable pill. */
data class DLaunchedThread(
    val threadId: String,
    val title: String = "",
    val projectId: String = "",
    val projectName: String = "",
    val machine: String = "",
    val label: String = "",
    val url: String = "",
    val replyTo: String = "",
    val at: Long = 0L,
) {
    fun displayLabel(): String {
        val trimmed = label.trim()
        if (trimmed.isNotEmpty()) return trimmed
        val p = projectName.trim().trimStart('%')
        val t = title.trim()
        val tid = threadId.trim()
        val base = when {
            p.isNotEmpty() && t.isNotEmpty() -> "%$p · $t"
            t.isNotEmpty() -> t
            p.isNotEmpty() -> "%$p · $tid"
            else -> tid
        }
        val m = machine.trim().trimStart('~')
        return if (m.isEmpty()) base else "$base · ~$m"
    }
    fun openUrl(): String = url.trim().ifEmpty { "backplane://thread/${threadId.trim()}" }
}
fun dedupeLaunchedThreads(items: List<DLaunchedThread>): List<DLaunchedThread> {
    if (items.isEmpty()) return emptyList()
    val seen = HashSet<String>()
    val out = ArrayList<DLaunchedThread>(items.size)
    for (item in items) {
        val tid = item.threadId.trim()
        if (tid.isEmpty() || !seen.add(tid)) continue
        out.add(if (tid == item.threadId) item else item.copy(threadId = tid))
    }
    return out
}
fun parseLaunchedThreads(a: JSONArray?): List<DLaunchedThread> = dedupeLaunchedThreads(
    a.list {
        DLaunchedThread(
            threadId = it.str("threadId"),
            title = it.str("title"),
            projectId = it.str("projectId"),
            projectName = it.str("projectName"),
            machine = it.str("machine"),
            label = it.str("label"),
            url = it.str("url"),
            replyTo = it.str("replyTo"),
            at = it.lng("at"),
        )
    },
)
/**
 * A reference word of a message or a draft (data/1 `refs`; docs/PHONE-DATA.md, Pills): the word as written with its sigil, what kind of thing
 * it names (`bot`, `thread`, `project`, `room`, `machine`, `model`, `skill`), the id the app opens ("" for a model, a machine and a skill), the
 * name of what it points at and a line about it ("" when none). A skill's `label` is its full name and `state` how it stands in the thread
 * (`ok`: the agent loads it itself, `file`: it is told to read its SKILL.md, `missing`: no such skill); "" for the other kinds.
 */
data class DPillRef(val word: String, val kind: String, val id: String, val label: String, val desc: String = "", val state: String = "") {
    val skill get() = kind == "skill"
    val missing get() = state == "missing"
    companion object {
        /** A sigil's kind, "" for a character that is none. */
        fun kindOf(sigil: Char): String = when (sigil) { '@' -> "bot"; '>' -> "thread"; '%' -> "project"; '#' -> "room"; '&' -> "model"; '~' -> "machine"; '$' -> "skill"; else -> "" }
    }
    /** What Open on its popup asks the hub to open (DataLinks.kt `openLink`, the hub's link.resolve): a thread, a project, a bot's chat or a room that has an id; null for the rest. */
    val link: String? get() = if (id.isEmpty() || kind !in setOf("thread", "project", "bot", "room")) null
        else "backplane://$kind/" + java.net.URLEncoder.encode(id, "UTF-8").replace("+", "%20").replace("%7E", "~")
}
/** The refs of a `refs` array: a kind this app knows, on a word written with that kind's sigil. Anything else stays text. */
fun parsePillRefs(a: JSONArray?): List<DPillRef> = a.list { it }.mapNotNull { o ->
    val word = o.str("word"); val kind = o.str("kind")
    if (word.length < 2 || kind.isEmpty() || DPillRef.kindOf(word[0]) != kind) return@mapNotNull null
    if (kind == "skill") DPillRef(word, kind, "", o.str("name").ifEmpty { o.str("label") }.ifEmpty { word.drop(1) }, o.str("desc"), o.str("state").ifEmpty { "ok" })
    else DPillRef(word, kind, o.str("id"), o.str("label").ifEmpty { word.drop(1) }, o.str("desc"))
}
/** Restore to before this (data/1 `restore`): the turn (0: a snapshot from before it was named), its short commit, the short info its confirm shows. */
data class DRestore(val turn: Long, val commit: String, val info: String)
/** A spoken message's mark: the engine, its mean confidence (0..1, null unknown), the words it was unsure of, typed in after. */
data class DVoiceMark(val stt: String, val conf: Double?, val doubt: List<String>, val edited: Boolean)
fun parseVoiceMark(o: JSONObject) = DVoiceMark(o.str("stt"), if (o.has("conf") && !o.isNull("conf")) o.optDouble("conf") else null, o.optJSONArray("doubt")?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: emptyList(), o.optBoolean("edited", false))
/** What a reply answers (docs/PHONE-DATA.md, Entry): the message's id and its first line. */
data class DReplyTo(val id: String, val quote: String)
/**
 * Mailroom push notification card (data/1 `push`): one update, or a burst of them in one card. The hub says every word: `title`, `body` and `next`
 * are plain (a folded row, a read card's line); `titleMd`, `previewMd`, `bodyMd` and `nextMd` are the same as Markdown with every mark closed
 * (`previewMd` only when the body folds); `links` are the card's buttons.
 */
data class DPushLink(val label: String, val url: String)
data class DPushItem(val kind: String, val badge: String, val tone: String, val title: String, val body: String, val source: String, val ref: String, val refLabel: String, val refUrl: String, val checks: String, val next: String, val at: Long,
    val titleMd: String = "", val bodyMd: String = "", val previewMd: String = "", val nextMd: String = "", val links: List<DPushLink> = emptyList(), val project: DProject? = null) {
    /** The buttons as the hub lists them; an older hub's one (`refLabel`, `refUrl`). */
    val shownLinks: List<DPushLink> get() = links.ifEmpty { if (refLabel.isEmpty() || refUrl.isEmpty()) emptyList() else listOf(DPushLink(refLabel, refUrl)) }
    /** A field's Markdown, or its plain words from a hub that sends none. */
    val titleText: String get() = titleMd.ifEmpty { title }
    val bodyText: String get() = bodyMd.ifEmpty { body }
    val nextText: String get() = nextMd.ifEmpty { next }
}
data class DPush(val urgent: Boolean, val acked: Boolean, val summary: String, val items: List<DPushItem>)
fun parsePush(o: JSONObject) = DPush(
    o.optBoolean("urgent", false), o.optBoolean("acked", false), o.str("summary"),
    o.optJSONArray("items").list {
        DPushItem(it.str("kind"), it.str("badge"), it.str("tone"), it.str("title"), it.str("body"), it.str("source"), it.str("ref"), it.str("refLabel"), it.str("refUrl"), it.str("checks"), it.str("next"), it.lng("at"),
            it.str("titleMd"), it.str("bodyMd"), it.str("previewMd"), it.str("nextMd"),
            it.optJSONArray("links").list { l -> DPushLink(l.str("label"), l.str("url")) }.filter { l -> l.label.isNotEmpty() && l.url.isNotEmpty() },
            it.optJSONObject("project")?.let(::parseProject)?.takeIf { project -> project.title.isNotBlank() })
    },
)
fun pushJson(p: DPush): JSONObject = JSONObject().put("urgent", p.urgent).put("acked", p.acked).put("summary", p.summary).put("items", JSONArray(p.items.map {
    JSONObject().put("kind", it.kind).put("badge", it.badge).put("tone", it.tone).put("title", it.title).put("body", it.body).put("source", it.source).put("ref", it.ref).put("refLabel", it.refLabel).put("refUrl", it.refUrl).put("checks", it.checks).put("next", it.next).put("at", it.at)
        .put("titleMd", it.titleMd).put("bodyMd", it.bodyMd).put("previewMd", it.previewMd).put("nextMd", it.nextMd)
        .put("project", it.project?.let { p -> JSONObject().put("id", p.id).put("title", p.title).put("icon", p.icon).put("css", p.css) })
        .put("links", JSONArray(it.links.map { l -> JSONObject().put("label", l.label).put("url", l.url) }))
}))
/** A `/give` received: where it came from, the person's note, the summary and what the work touched; a reference opens by `link.resolve {url, thread}`. */
data class DHandoff(val from: String, val title: String, val note: String, val summary: String, val refs: List<DRef>, val fromMachine: String = "", val gitBranch: String = "", val gitStatus: String = "", val patchPath: String = "")
data class DRef(val kind: String, val label: String, val url: String, val thread: String)
fun parseHandoff(o: JSONObject) = DHandoff(o.str("from"), o.str("title"), o.str("note"), o.str("summary"), o.optJSONArray("refs").list { DRef(it.str("kind"), it.str("label"), it.str("url"), it.str("thread")) }, o.str("from_machine"), o.str("git_branch"), o.str("git_status"), o.str("patch_path"))
fun handoffJson(h: DHandoff): JSONObject = JSONObject().put("from", h.from).put("title", h.title).put("note", h.note).put("summary", h.summary)
    .put("from_machine", h.fromMachine).put("git_branch", h.gitBranch).put("git_status", h.gitStatus).put("patch_path", h.patchPath)
    .put("refs", JSONArray(h.refs.map { JSONObject().put("kind", it.kind).put("label", it.label).put("url", it.url).put("thread", it.thread) }))
/** The `term` of a kind:"term" entry: the key its screen is read and watched under, and what it ran. */
data class DTermRef(val key: String, val id: String, val title: String, val cols: Int, val rows: Int, val cmd: String)
/** Sidebar names can match a catalog message. Identify controls by the hub's fields, before translating. */
internal object SidebarText {
    fun section(title: String, id: String) = if (id.startsWith("group:")) title else Tr.t(title)

    // The hub sends both real groups and No group as "group". Only the latter has an empty destination.
    fun groupTarget(label: String, id: String, value: String) =
        if (id == "group" && value.substringAfter('\u001f', "").isNotEmpty()) label else Tr.t(label)

    // present/screen.rs sends complete phrases. Pass the name as a literal argument so Tr.t can't translate it too.
    fun machineLine(text: String, local: Boolean = false): String {
        fun name(s: String) = if (local && s == "this machine") Tr.t(s) else s
        return when {
            text.startsWith("runs on ") -> Msg.android_mark_runs(name(text.removePrefix("runs on ")))
            text.startsWith("also on ") -> Msg.android_mark_also(text.removePrefix("also on "))
            text.startsWith("on ") -> Msg.android_machine_on(text.removePrefix("on "))
            text.startsWith("Wait for ") -> Msg.teach_step_wait(text.removePrefix("Wait for "))
            text.startsWith("New thread on ") -> Msg.android_mark_newon(name(text.removePrefix("New thread on ")))
            else -> Tr.t(text)
        }
    }
}

/** Where a project or thread of another machine runs (docs/PHONE-DATA.md, Your machines): `short` on a row, `name` in the header, `label` "on desktop" after a project's name, `runs` "runs on desktop" over the composer; `away` draws it dimmer. */
data class DMark(val name: String, val short: String, val away: Boolean, val label: String, val runs: String)
/** A choice of where a new thread starts: `value` is the project id there (this machine's, or `<link>~<id>`). */
data class DNewOn(val value: String, val label: String, val away: Boolean) {
    // Older hubs include the away marker in the label. An online name may itself end in " (away)".
    private val markedAway get() = away && label.startsWith("New thread on ") && label.endsWith(" (away)")
    val line: String get() = if (markedAway) Msg.ios_newon_away(label.removePrefix("New thread on ").removeSuffix(" (away)"))
        else SidebarText.machineLine(label, local = '~' !in value)
    val displayLabel: String get() = line + if (away && !markedAway) " · " + Msg.android_away else ""
}
/** A row of the machine switcher (the title's menu): "" every machine, "@here" this one, else a linked machine's name. */
data class DChip(val value: String, val label: String, val on: Boolean, val away: Boolean, val hint: String) {
    val displayLabel: String get() = if (value.isEmpty()) Msg.machines_switch_all else if (value == "@here" && label == "This machine") Tr.t(label) else label
}
fun parseMark(o: JSONObject?) = o?.takeIf { it.optString("name").isNotEmpty() }?.let { DMark(it.str("name"), it.str("short"), it.optBoolean("away"), it.str("label"), it.str("runs")) }
fun parseChips(a: JSONArray?) = a.list { DChip(it.str("value"), it.str("label"), it.optBoolean("on"), it.optBoolean("away"), it.str("hint")) }
fun markJson(m: DMark?): Any = if (m == null) JSONObject.NULL else JSONObject().put("name", m.name).put("short", m.short).put("away", m.away).put("label", m.label).put("runs", m.runs)
data class DProject(val id: String, val title: String, val root: String, val threadCount: Int, val updatedAt: Long, val waiting: Int, val icon: String = "folder", val css: String = "", val settledCount: Int? = null,
    val mark: DMark? = null, val also: String = "", val newOn: List<DNewOn> = emptyList(), val runsOn: String = "", val key: String = "", val gone: Boolean = false) // runsOn: "runs on desktop", where a new thread starts (the first of newOn) // settledCount: the hub's count (feature `settled`), null from a hub before it
data class DThread(
    val id: String, val project: String, val title: String, val state: String, val updatedAt: Long, val pinned: Boolean, val settled: Boolean,
    val archived: Boolean, val provider: String, val model: String, val preview: String, val waiting: Int,
    val parent: String = "", val effort: String = "", val runtime: String = "", val chip: String = "", val settledAt: Long = 0, // chip: the composer's "claude / opus / high", in the hub's words
    val history: Boolean = false, // an old Scratch chat (feature history): listed under Conversation history, never under a project
    val mark: DMark? = null, // the machine it runs on when it is another one; null for this hub's own
    val pinOrder: Int = 0, // where a pinned thread stands on its project's Pinned shelf (the hub's order: as pinned, or as dragged)
    val status: String = "", // the sidebar dot's word (feature status): active, waiting, blocked, failed, stalled, finished (the desktop's green dot: done, not yet settled), settled, inactive; "" from an older hub
    val swarm: String = "", // the swarm room this thread is a member of (feature swarm), "" for none: left out of its project's list, which shows the swarm once
    val memory: DMemory? = null, // infinite context: how far its memory is written (the hub's bots/recall/progress.rs); null for a thread without it
    val planMode: DPlanMode? = null,
    val forkOf: String = "", // a fork: the thread it forked from (data/1 `forkOf`); its menu offers Back to the original
    val chipResetAt: Long = 0, // epoch seconds for the percentage in chip
    val ctxPct: Int = -1, // how full its context is, 0..100 (data/1 `ctxPct`, the desktop composer's "ctx N%"); -1 not known
    val bot: String = "", // the bot whose own thread it is (docs/BOT-THREADS.md); "" for a project's, a chat or a bot's chat
    val suggest: String = "", // the next prompt its agent predicted (data/1 `suggest`), for the empty message box; "" for none
)
/** The predicted prompts this phone no longer offers: `by` thread those put away with × or by a message sent (while the hub still says those very words), and
 *  the threads a message was `sent` to from here, and when: what the hub says until its turn runs, or for [SENT_FOR] (it may run unseen), is put away too. */
data class SuggestAway(val by: Map<String, String> = emptyMap(), val sent: Map<String, Long> = emptyMap()) {
    /** What the strip over the box shows of what the hub says; "" for nothing, while there is a draft or a turn runs. */
    fun offer(thread: String, hub: String, draft: String, running: Boolean = false) = if (draft.isEmpty() && !running && by[thread] != hub && thread !in sent) hub else ""
    fun put(thread: String, hub: String) = copy(by = by + (thread to hub))
    /** `hub`: what it says there now. */
    fun sent(thread: String, hub: String, now: Long = System.currentTimeMillis()) = SuggestAway(if (hub.isEmpty()) by else by + (thread to hub), sent + (thread to now))
    /** The hub's word now: another prediction (or none) ends the one put away, a running turn or time the wait after a send. */
    fun heard(thread: String, hub: String, running: Boolean, now: Long = System.currentTimeMillis()): SuggestAway {
        val waits = sent[thread]?.let { !running && now - it <= SENT_FOR } ?: false
        return SuggestAway(if (waits && hub.isNotEmpty()) by + (thread to hub) else if (thread in by && by[thread] != hub) by - thread else by, if (waits) sent else sent - thread)
    }
    companion object { const val SENT_FOR = 10_000L }
}
/** Same rounded-up minutes and localized units as the desktop account chip. */
internal fun chipResetTime(at: Long, now: Long): String? {
    if (at <= now) return null
    val minutes = (at - now - 1) / 60 + 1
    return when {
        minutes >= 1440 -> Msg.gpui_acct_in_days(minutes / 1440, minutes / 60 % 24)
        minutes >= 60 -> Msg.gpui_acct_in_hours(minutes / 60, minutes % 60)
        else -> Msg.gpui_acct_in_minutes(minutes)
    }
}

/** A thread's memory progress, every word the hub's: the bar is [done] of [total], [state] caught | behind | held. */
data class DMemory(val done: Long, val total: Long, val state: String, val line: String, val status: String, val lines: String, val viewLine: String) {
    val fill: Float get() = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else 1f
}
fun parseMemory(o: JSONObject?) = o?.takeIf { it.has("total") }?.let { DMemory(it.lng("done"), it.lng("total"), it.str("state"), it.str("line"), it.str("status"), it.str("lines"), it.str("viewLine")) }
// the picker under the composer (`thread.picker`): sections the hub lists, drawn in order; a press is `thread.pick`
data class DChoice(val label: String, val value: String, val on: Boolean, val ok: Boolean, val why: String, val cost: String = "", val note: String = "") // cost: a speed detent's against Normal; note: CLI description (e.g. Codex effort note)
data class DPickerSection(val title: String, val action: String, val choices: List<DChoice>, val dial: Boolean = false) // dial: the speed dial (issue #1166)
/** favorites: the starred models (`models.favorites`, the same on every machine and client); null from a hub that keeps none */
data class DPicker(val chip: String, val sections: List<DPickerSection>, val favorites: List<DFavorite>? = null) {
    /** The approval level in force, in the hub's words ("Full access"); "" when the hub lists none. */
    val approval: String get() = sections.firstOrNull { it.action == "runtime" }?.choices?.firstOrNull { it.on }?.label ?: ""
}
/** What a new thread will run with, chosen before it exists. */
data class DNewThreadChoice(val provider: String? = null, val model: String? = null, val effort: String? = null, val runtime: String? = null, val speed: String? = null) {
    fun set(action: String, value: String) = when (action) { "provider" -> copy(provider = value, model = "", effort = "", speed = ""); "model" -> copy(model = value); "effort" -> copy(effort = value); "speed" -> copy(speed = value); else -> copy(runtime = value) }
    /** `skipEmpty` (`thread.create`): what was not picked is not sent and is then the hub's default, as on the desktop. An empty model is a pick too: the picker's "default". */
    fun into(p: JSONObject, skipEmpty: Boolean = false): JSONObject { listOf("provider" to provider, "model" to model, "effort" to effort, "runtime" to runtime, "speed" to speed).forEach { (k, v) -> if (v != null && (v.isNotEmpty() || !skipEmpty || k == "model")) p.put(k, v) }; return p }
}
fun parsePicker(o: JSONObject) = DPicker(o.str("chip"), o.optJSONArray("sections").list { s -> DPickerSection(s.str("title"), s.str("action"), s.optJSONArray("choices").list { c -> DChoice(c.str("label").ifEmpty { c.str("value") }, c.str("value"), c.optBoolean("on"), c.optBoolean("ok", true), c.str("why"), c.str("cost"), c.str("note")) }, s.optBoolean("dial")) }, o.optJSONArray("favorites")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map(::parseFavorite) })
/** Multi-word case-insensitive filter shared by composer and swarm model pickers (never truncates; normalizes version hyphens and dots with digit boundaries). */
object ModelFilter {
    private fun isAsciiDigit(c: Char): Boolean = c in '0'..'9'
    fun normalizeVersions(s: String): String {
        val low = s.lowercase()
        val out = StringBuilder(low.length)
        var i = 0
        while (i < low.length) {
            val ch = low[i]
            if (ch == '-' && i > 0 && i + 1 < low.length && isAsciiDigit(low[i - 1]) && isAsciiDigit(low[i + 1])) {
                var l = i
                while (l > 0 && isAsciiDigit(low[l - 1])) l--
                var r = i + 1
                while (r < low.length && isAsciiDigit(low[r])) r++
                val llen = i - l
                val rlen = r - (i + 1)
                var afterYear = false
                if (l >= 2 && low[l - 1] == '-') {
                    var y = l - 1
                    while (y > 0 && isAsciiDigit(low[y - 1])) y--
                    afterYear = (l - 1 - y) >= 4
                }
                if (llen in 1..3 && rlen in 1..3 && !afterYear) {
                    out.append('.')
                    i++
                    continue
                }
            }
            out.append(ch)
            i++
        }
        return out.toString()
    }
    private fun containsWord(hay: String, w: String): Boolean {
        if (!w.contains('.')) return hay.contains(w)
        val lb = isAsciiDigit(w.first())
        val rb = isAsciiDigit(w.last())
        var from = 0
        while (from <= hay.length - w.length) {
            val start = hay.indexOf(w, from)
            if (start < 0) return false
            val end = start + w.length
            val okL = !lb || start == 0 || !isAsciiDigit(hay[start - 1])
            val okR = !rb || end == hay.length || !isAsciiDigit(hay[end])
            if (okL && okR) return true
            from = start + 1
        }
        return false
    }
    fun matches(query: String, vararg fields: String): Boolean {
        val words = normalizeVersions(query).trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
        if (words.isEmpty()) return true
        val hay = normalizeVersions(fields.joinToString(" "))
        return words.all { containsWord(hay, it) }
    }
    fun filterChoices(choices: List<DChoice>, query: String): List<DChoice> =
        choices.filter { matches(query, it.value, it.label, it.note) }
    fun filterModels(models: List<DModel>, query: String): List<DModel> =
        models.filter { matches(query, it.value, it.label) }
}
/** The speed dial's geometry, the desktop's (native/gpui/src/screens/dial.rs): detents 90° apart within 240°, centred on twelve o'clock, clockwise positive. */
object DialGeometry {
    fun angles(n: Int): List<Double> { if (n <= 1) return if (n == 1) listOf(0.0) else emptyList(); val step = minOf(240.0 / (n - 1), 90.0); val from = -step * (n - 1) / 2; return (0 until n).map { from + step * it } }
    fun nearest(n: Int, deg: Double): Int = angles(n).withIndex().minByOrNull { kotlin.math.abs(it.value - deg) }?.index ?: 0
    fun angle(cx: Float, cy: Float, x: Float, y: Float): Double = Math.toDegrees(kotlin.math.atan2((x - cx).toDouble(), (cy - y).toDouble()))
}

fun parseOption(o: JSONObject) = DOption(o.str("id"), o.str("label").ifEmpty { o.str("id") }, o.str("description"), o.str("authAction"))
fun parseAsk(o: JSONObject) = DAsk(o.str("id"), o.str("state"), o.str("question"), o.optJSONArray("options").list(::parseOption), if (o.has("answered") && !o.isNull("answered")) o.str("answered") else null, o.str("kind"), o.optBoolean("revise", false), o.str("head"), o.optBoolean("multi", false), o.optBoolean("allowOther", false), o.str("authAction"), o.str("authServer"))
fun parseEntry(o: JSONObject) = DEntry(
    o.str("id"), o.str("kind"), o.str("text"), o.lng("at"), o.optString("clientId", "").ifEmpty { null }, o.optString("replaces", "").ifEmpty { null },
    o.optBoolean("live", false),
    o.optJSONObject("tool")?.let { DTool(it.str("name"), it.str("summary"), it.str("state"), it.str("sub"), it.str("result")) },
    o.optJSONObject("ask")?.let(::parseAsk),
    o.optJSONArray("attachments").list { DAttachment(it.str("id"), it.str("name"), it.str("mime"), it.lng("bytes")) },
    label = o.str("label"), tone = o.str("tone"), folds = o.optBoolean("folds", false), card = o.str("card"), agentOnly = o.optBoolean("agentOnly", false),
    term = o.optJSONObject("term")?.let { DTermRef(it.str("key"), it.str("id"), it.str("title"), it.optInt("cols", 80), it.optInt("rows", 24), it.str("cmd")) },
    handoff = o.optJSONObject("handoff")?.let(::parseHandoff),
    push = o.optJSONObject("push")?.let(::parsePush),
    launched = parseLaunchedThreads(o.optJSONArray("launched")),
    replyTo = o.optJSONObject("replyTo")?.takeIf { it.str("id").isNotEmpty() }?.let { DReplyTo(it.str("id"), it.str("quote")) },
    replyAlso = o.optJSONArray("replyAlso")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.filter { it.str("id").isNotEmpty() }.map { DReplyTo(it.str("id"), it.str("quote")) } } ?: emptyList(),
    voice = o.optJSONObject("voice")?.let(::parseVoiceMark),
    copy = parseCopy(o.optJSONArray("copy")),
    attached = o.optJSONArray("attached").list { DAttachedFile(it.str("name"), it.str("path")) },
    restore = o.optJSONObject("restore")?.let { DRestore(it.lng("turn"), it.str("commit"), it.str("info")) },
    h = o.str("h"),
    queued = o.optBoolean("queued", false),
    refs = parsePillRefs(o.optJSONArray("refs")),
    links = parseNamedLinks(o.optJSONArray("links")),
    imageEntry = o.optString("imageEntry"),
    files = parseFileLinks(o.optJSONArray("files")),
    images = o.optJSONArray("images")?.let { a -> (0 until a.length()).mapNotNull { a.optString(it).takeIf(String::isNotEmpty) } } ?: emptyList(),
)
/** A review card's heading from the hub's label ("Code review · 2 comments on 1 file"): what it is, and the count said dim after it ("" when the label has none). */
fun reviewCardHead(label: String): Pair<String, String> = label.indexOf(" · ").let { if (it < 0) label.trim() to "" else label.substring(0, it).trim() to label.substring(it + 3).trim() }
fun parseFileLinks(a: JSONArray?) = a.list { DFileLink(it.str("path"), it.str("name"), it.lng("size"), it.str("open").ifEmpty { "download" }, it.str("project"), it.str("absPath")) }.filter { it.path.isNotEmpty() }
fun parseProject(o: JSONObject) = DProject(o.str("id"), o.str("title"), o.str("root"), o.optInt("threadCount", 0), o.lng("updatedAt"), o.optInt("waiting", 0), o.optString("icon", "folder"), o.optString("css"), if (o.has("settledCount") && !o.isNull("settledCount")) o.optInt("settledCount") else null,
    parseMark(o.optJSONObject("mark")), o.str("also"), o.optJSONArray("newOn").list { DNewOn(it.str("value"), it.str("label"), it.optBoolean("away")) }, o.str("runsOn"), o.str("key"), o.optBoolean("gone"))
fun parseThread(o: JSONObject) = DThread(
    o.str("id"), o.str("project"), o.str("title"), o.str("state"), o.lng("updatedAt"), o.optBoolean("pinned"), o.optBoolean("settled"), o.optBoolean("archived"),
    o.str("provider"), o.str("model"), o.str("preview"), o.optInt("waiting", 0), o.str("parent"), o.str("effort"), o.str("runtime"), o.str("chip"), o.lng("settledAt"), o.optBoolean("history"), parseMark(o.optJSONObject("mark")), o.optInt("pinOrder", 0), o.str("status"), o.str("swarm"), parseMemory(o.optJSONObject("memory")), parsePlanMode(o.optJSONObject("planMode")), forkOf = o.str("forkOf"), chipResetAt = o.lng("chipResetAt"), ctxPct = o.optInt("ctxPct", -1), suggest = o.str("suggest"), bot = o.str("bot"),
)
fun parseProjects(a: JSONArray?) = a.list(::parseProject)
fun parseThreads(a: JSONArray?) = a.list(::parseThread)
// an entry without an id (a hub that sent none) is keyed by its place, so a list never repeats a key
fun parseEntries(a: JSONArray?) = a.list(::parseEntry).mapIndexed { i, e -> if (e.id.isEmpty()) e.copy(id = "~$i:${e.kind}:${e.at}") else e }

// A thread's background work and locks (thread.work, the "work" push): the rows the hub decides, each with what its button sends.
data class DWorkRow(val title: String, val kind: String, val state: String, val doing: String, val act: String, val value: String, val label: String, val key: String = "", val meta: String = "") // key: a subagent's, to open its view
data class DWork(val word: String, val live: Int, val rows: List<DWorkRow>)
// Who holds a lock (locks.list, the "locks" push): `line` is the hub's words for it.
data class DLock(val name: String, val holder: String, val thread: String, val line: String, val waiting: Int)
fun parseWork(o: JSONObject) = DWork(o.str("word"), o.optInt("live", 0), o.optJSONArray("rows").list { DWorkRow(it.str("title"), it.str("kind"), it.str("state"), it.str("doing"), it.str("act"), it.str("value"), it.str("label"), if (it.has("detail") && !it.isNull("detail")) it.str("key") else "", it.str("meta")) })
/** One subagent's own view (feature subview: `thread.sub`, the `sub` push): its head as its panel row says it, and its steps as entries, oldest first. */
data class DSubView(val key: String, val thread: String, val title: String, val state: String, val live: Boolean, val meta: String, val took: String, val where: String, val ask: String,
    val outcome: String, val act: String, val value: String, val label: String, val more: Int, val entries: List<DEntry>)
fun parseSubView(o: JSONObject) = DSubView(o.str("key"), o.str("thread"), o.str("title"), o.str("state"), o.optBoolean("live"), o.str("meta"), o.str("took"), o.str("where"), o.str("ask"),
    o.str("outcome"), o.str("act"), o.str("value"), o.str("label"), o.optInt("more", 0), o.optJSONArray("entries").list(::parseEntry))
fun parseLocks(a: JSONArray?) = a.list { DLock(it.str("name"), it.str("holder"), it.str("thread"), it.str("line"), it.optInt("waiting", 0)) }

/** Conversation history (`history.list`): the old Scratch chats. `live` always have a row; `rows` only while the group is open; `count` is every chat. */
data class DHistory(val count: Int = 0, val live: List<DThread> = emptyList(), val rows: List<DThread> = emptyList(), val next: String? = null) {
    /** What the home list shows under the group's row: the live chats, then the rest when it is open. No row here ever starts a chat. */
    fun shown(open: Boolean): List<DThread> = live + (if (open) rows.filter { r -> live.none { it.id == r.id } } else emptyList())
    /** The group's row: drawn while any chat is in it. */
    val title get() = Msg.android_history_title(count)
    companion object {
        fun parse(o: JSONObject, before: DHistory? = null) = DHistory(o.optInt("count"), parseThreads(o.optJSONArray("live")),
            (before?.rows ?: emptyList()) + parseThreads(o.optJSONArray("threads")), if (o.isNull("next") || !o.has("next")) null else o.optString("next"))
    }
}

/** A row of the queue strip over the composer (`thread.queue`, docs/PHONE-DATA.md), the hub's or this phone's own outbox's. */
data class QButton(val label: String, val action: String, val value: String)
data class QRow(val msg: String, val tag: String, val text: String, val buttons: List<QButton>, val delivery: DDelivery? = null) {
    /** What the row says of the message: with a status line under it, the message's own first line (the hub's `Refused` text ends in its own
     *  English reason in brackets, which the status line says in the person's language); else the hub's text as it is. */
    fun shownText(): String {
        if (delivery == null) return text
        val whole = buttons.firstOrNull { it.action == "o-edit" }?.value?.substringAfter('\u001f', "") ?: ""
        return whole.lineSequence().map { it.trim() }.firstOrNull { it.isNotEmpty() }?.take(200) ?: text
    }
    fun buttonLabel(button: QButton): String = when {
        delivery != null && button.action == "o-edit" -> Tr.key("delivery.action.edit")
        delivery != null && button.action == "o-remove" -> Tr.key("delivery.action.remove")
        else -> Tr.t(button.label)
    }

    companion object {
        fun parse(row: JSONObject): QRow {
            val b = row.optJSONArray("buttons")
            return QRow(row.optString("msg"), row.optString("tag"), row.optString("text"),
                if (b == null) emptyList() else (0 until b.length()).mapNotNull { b.optJSONObject(it) }.map { QButton(it.optString("label"), it.optString("action"), it.optString("value")) },
                parseDelivery(row.optJSONObject("delivery")))
        }
        fun list(a: JSONArray?): List<QRow> = if (a == null) emptyList() else (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map(::parse)
    }
}

/** Where a held message stands (the delivery ladder: present/delivery.rs, on a `thread.queue` row as `delivery`): the row's status line.
 *  The hub sends a key and values; this app says them ([HubSays]). The row keeps its one Edit and Remove: the ladder's own `edit`,
 *  `remove` and `cancel` are those two presses, and `wait` is no press at all, so none of them is drawn again. Pure: DeliveryLineTest. */
data class DDelivery(val state: String, val labelKey: String, val args: Map<String, Any>, val tone: String, val actions: List<DSaidAction>) {
    /** The status line; null when this build cannot say it whole (an unknown key, a value missing): then nothing is drawn under the row. */
    fun line(recipient: String? = null): String? {
        val values = if (!recipient.isNullOrBlank() && args["bot"] is String) args + ("bot" to recipient) else args
        return HubSays.line(labelKey, values)
    }
    /** Not sent, and it will not go as it is: the line is drawn in the error colour. */
    val failed: Boolean get() = tone == "attention"
    /** What the ladder offers that the row's own buttons do not already do (Choose another machine), with words: id and label. */
    fun extra(): List<Pair<String, String>> = actions.filter { it.id == "choose_machine" }.mapNotNull { a -> HubSays.line(a.labelKey)?.let { a.id to it } }

}
fun parseDelivery(o: JSONObject?): DDelivery? = o?.takeIf { it.optString("label_key").isNotEmpty() }?.let {
    DDelivery(it.str("state"), it.str("label_key"), HubSays.args(it.optJSONArray("args")), it.str("tone"), saidActions(it.optJSONArray("allowed_actions")))
}

/** The designated home machine for Bub and shared state (docs/PHONE-DATA.md, The home). */
data class DHomeMoving(val to: String, val state: String, val step: String = "", val note: String = "", val done: Int? = null, val total: Int? = null) {
    val progress: Float? get() = if (state == "moving" && done != null && total != null && total > 0) (done.toFloat() / total.toFloat()).coerceIn(0f, 1f) else null
}
data class DHome(
    val kind: String,
    val id: String,
    val name: String,
    val online: Boolean,
    val awaySince: Long? = null,
    val queuedCount: Int = 0,
    val canMoveHere: Boolean = false,
    val moving: DHomeMoving? = null,
) {
    fun awayLine(): Pair<String, Boolean>? {
        val mv = moving
        if (mv != null) {
            if (mv.state == "moving") {
                return (if (mv.step.isNotEmpty()) Msg.home_moving_step(mv.to, mv.step) else Msg.home_moving(mv.to)) to false
            }
            if (mv.state == "failed") {
                return (if (mv.note.isNotEmpty()) Msg.home_move_failed_note(mv.note) else Msg.home_move_failed) to true
            }
        }
        if (online) return null
        val n = name.ifEmpty { "home" }
        val time = if (awaySince != null && awaySince > 0L) {
            java.text.SimpleDateFormat("HH:mm", java.util.Locale.getDefault()).format(java.util.Date(awaySince))
        } else null
        val text = when {
            time != null && queuedCount > 0 -> Msg.home_away_since_queued(n, time, queuedCount)
            time != null -> Msg.home_away_since(n, time)
            queuedCount > 0 -> Msg.home_away_queued(n, queuedCount)
            else -> Msg.home_away(n)
        }
        return text to false
    }
}
fun parseHome(o: JSONObject?): DHome? = o?.takeIf { it.optString("kind").isNotEmpty() }?.let {
    val mv = it.optJSONObject("moving")?.let { m ->
        DHomeMoving(
            m.str("to"), m.str("state"), m.str("step"), m.str("note"),
            done = if (m.has("done") && !m.isNull("done")) m.optInt("done") else null,
            total = if (m.has("total") && !m.isNull("total")) m.optInt("total") else null,
        )
    }
    DHome(
        kind = it.str("kind"),
        id = it.str("id"),
        name = it.str("name"),
        online = it.optBoolean("online", true),
        awaySince = if (it.has("awaySince") && !it.isNull("awaySince")) it.lng("awaySince") else null,
        queuedCount = it.optInt("queuedCount", 0),
        canMoveHere = it.optBoolean("canMoveHere", false),
        moving = mv,
    )
}

/** A bot's presence (feature `presence`, docs/PHONE-DATA.md): where it lives and its one line. The hub names the line by catalog key
 *  (`label_key`) with its values (`args`); this app says it in its own language. Nothing here is decided by the phone. */
data class DPresenceHome(val mid: String, val name: String, val kind: String, val here: Boolean, val online: Boolean)
data class DPresence(
    val bid: String, val name: String, val home: DPresenceHome?, val state: String, val labelKey: String,
    val args: Map<String, Any>, val tone: String, val attention: Boolean, val actions: List<String>, val revision: String,
    val moveProgress: Float? = null,
) {
    /** The line to draw; null while there is nothing to know or for a key this build has no words for (never a key on screen). */
    fun line(): Pair<String, Boolean>? {
        if (!attention || labelKey.isEmpty()) return null
        val text = Tr.keyed(labelKey, args)
        return if (text == labelKey) null else text to (tone == "bad")
    }
    fun offers(id: String) = id in actions
    /** Where the bot lives, with what that machine is: "Desktop (this computer)", "cloud-vm (Cloud VM)". */
    val whereText: String get() {
        val h = home ?: return ""
        if (h.here) return Tr.keyed("presence.home.here", mapOf("home" to h.name))
        // the kind's word is picked at run time; a kind this build has no word for leaves the name alone (never a key on screen)
        val kindKey = "presence.kind." + h.kind
        return if (Tr.has(kindKey)) Tr.keyed("presence.home.kind", mapOf("home" to h.name, "kind" to Tr.key(kindKey))) else h.name
    }
}
/** The fleet bar (feature `fleet`, docs/PHONE-DATA.md): which version the person's machines are on, as a catalog key and values. Null from
 *  the hub for one machine. Drawn as one quiet line; nothing for a key this build cannot say or a line left with a hole. */
/** `calm`: the line only says every machine is on one version; the home screen leaves it to Settings and draws every other line. */
data class DFleet(val labelKey: String, val args: Map<String, Any>, val tone: String, val calm: Boolean = false) {
    fun line(): Pair<String, Boolean>? {
        if (labelKey.isEmpty()) return null
        val text = Tr.keyed(labelKey, args)
        return if (text == labelKey || text.contains("{")) null else text to (tone == "attention")
    }
}
fun parseFleet(o: JSONObject?): DFleet? = o?.takeIf { it.optString("label_key").isNotEmpty() }?.let {
    val args = LinkedHashMap<String, Any>()
    it.optJSONArray("args")?.let { a -> for (i in 0 until a.length()) a.optJSONObject(i)?.let { x -> args[x.optString("k")] = presenceArg(x) } }
    val labelKey = it.str("label_key")
    DFleet(labelKey, args, it.str("tone"), it.optBoolean("calm", labelKey == "fleet.current"))
}
/** A presence value as the catalog takes it ([HubSays.arg]); a value that cannot be said fills its place with nothing, as before. */
fun presenceArg(a: JSONObject): Any = HubSays.arg(a) ?: ""

/** What the hub hands a client to say (docs/PHONE-DATA.md): `{label_key, args: [{k, v, as?, currency?}]}`. This app says the key from its
 *  own catalog with the values written the phone's way; a key it has no words for, or a line left with an unfilled `{name}`, is null: the
 *  caller draws nothing (never a key or a brace on screen). Pure. */
object HubSays {
    /** The locale numbers, money and dates are written in: the phone's own when the app speaks its language, else the app's language. */
    val locale: java.util.Locale get() { val d = java.util.Locale.getDefault(); return if (d.language == Tr.lang) d else java.util.Locale(Tr.lang) }

    /** `as: "money"`: [v] in minor units of [currency] (a number, or a number in a string; may be fractional: 1.8 is $0.018), as [locale]
     *  writes that currency. A whole number of minor units keeps the currency's own digits (1314 is $13.14); a fraction keeps what it needs
     *  (up to three more digits), so a rate under a cent is never rounded to a cent. Null for a value that is no number or a code that is no currency. */
    fun money(v: Any?, currency: String, locale: java.util.Locale = this.locale): String? {
        val minor = (v as? Number)?.toString()?.toBigDecimalOrNull() ?: (v as? String)?.trim()?.toBigDecimalOrNull() ?: return null
        val cur = runCatching { java.util.Currency.getInstance(currency.trim().uppercase().ifEmpty { "USD" }) }.getOrNull() ?: return null
        val own = cur.defaultFractionDigits.coerceAtLeast(0)
        val major = minor.movePointLeft(own)
        val digits = major.stripTrailingZeros().scale().coerceIn(own, own + 3)
        val f = java.text.NumberFormat.getCurrencyInstance(locale)
        f.currency = cur; f.minimumFractionDigits = digits; f.maximumFractionDigits = digits; f.roundingMode = java.math.RoundingMode.HALF_UP
        return f.format(major)
    }
    /** `as: "time"`: a clock time today. */
    fun time(ms: Long, locale: java.util.Locale = this.locale, zone: java.util.TimeZone = java.util.TimeZone.getDefault()): String =
        java.text.SimpleDateFormat("HH:mm", locale).also { it.timeZone = zone }.format(java.util.Date(ms))
    /** `as: "datetime"`: a moment that may be days away (a grant's end): the day and the time, as [locale] writes them. */
    fun dateTime(ms: Long, locale: java.util.Locale = this.locale, zone: java.util.TimeZone = java.util.TimeZone.getDefault()): String =
        java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT, locale).also { it.timeZone = zone }.format(java.util.Date(ms))

    private val stampCals = ThreadLocal.withInitial { HashMap<String, java.util.Calendar>() }
    private val stampFmts = ThreadLocal.withInitial { HashMap<String, java.text.SimpleDateFormat>() }

    /** A message's time: `HH:mm` today, day + clock on another day of the same year, and with the year when it differs from [nowMs] in [zone]. */
    fun stamp(ms: Long, lang: String = Tr.lang, zone: java.util.TimeZone = java.util.TimeZone.getDefault(), nowMs: Long = System.currentTimeMillis()): String {
        if (ms <= 0L) return ""
        val zid = zone.id
        val cals = stampCals.get()!!
        val cal = cals.getOrPut(zid) { java.util.Calendar.getInstance(zone) }
        cal.timeInMillis = nowMs
        val nowYear = cal.get(java.util.Calendar.YEAR)
        val nowDoy = cal.get(java.util.Calendar.DAY_OF_YEAR)
        cal.timeInMillis = ms
        val sameYear = cal.get(java.util.Calendar.YEAR) == nowYear
        val sameDay = sameYear && cal.get(java.util.Calendar.DAY_OF_YEAR) == nowDoy
        val form = when {
            sameDay -> "hm"
            lang == "ja" -> if (sameYear) "ja" else "jay"
            lang == "es" -> if (sameYear) "es" else "esy"
            else -> if (sameYear) "en" else "eny"
        }
        val key = "$form|$zid"
        val fmt = stampFmts.get()!!.getOrPut(key) {
            val f = when (form) {
                "hm" -> java.text.SimpleDateFormat("HH:mm", java.util.Locale.getDefault())
                "ja" -> java.text.SimpleDateFormat("M月d日(E) HH:mm", java.util.Locale.JAPANESE)
                "jay" -> java.text.SimpleDateFormat("yyyy年M月d日(E) HH:mm", java.util.Locale.JAPANESE)
                "es" -> java.text.SimpleDateFormat("EEE d MMM HH:mm", java.util.Locale("es", "ES"))
                "esy" -> java.text.SimpleDateFormat("EEE d MMM yyyy HH:mm", java.util.Locale("es", "ES"))
                "en" -> java.text.SimpleDateFormat("EEE d MMM HH:mm", java.util.Locale.ENGLISH)
                else -> java.text.SimpleDateFormat("EEE d MMM yyyy HH:mm", java.util.Locale.ENGLISH)
            }
            f.timeZone = zone
            f
        }
        return fmt.format(java.util.Date(ms))
    }

    /** One value as the catalog takes it; null when it cannot be said (its place stays unfilled, so its line draws nothing). */
    fun arg(a: JSONObject, locale: java.util.Locale = this.locale, zone: java.util.TimeZone = java.util.TimeZone.getDefault()): Any? {
        val v = a.opt("v")?.takeIf { it != JSONObject.NULL }
        return when (a.optString("as")) {
            "time" -> ((v as? Number)?.toLong() ?: (v as? String)?.trim()?.toLongOrNull())?.let { time(it, locale, zone) }
            "datetime" -> ((v as? Number)?.toLong() ?: (v as? String)?.trim()?.toLongOrNull())?.let { dateTime(it, locale, zone) }
            "money" -> money(v, a.optString("currency"), locale)
            // the Cloud VM's memory comes as a bare count of gigabytes: with its unit, as the desktop and the web client write it
            else -> if (a.optString("k") == "memory" && v is String && bareNumber.matches(v.trim())) v.trim() + " GB" else v
        }
    }
    private val bareNumber = Regex("""\d+(\.\d+)?""")
    fun args(a: JSONArray?, locale: java.util.Locale = this.locale, zone: java.util.TimeZone = java.util.TimeZone.getDefault()): Map<String, Any> {
        val out = LinkedHashMap<String, Any>()
        if (a != null) for (i in 0 until a.length()) a.optJSONObject(i)?.let { x -> val k = x.optString("k"); if (k.isNotEmpty()) arg(x, locale, zone)?.let { out[k] = it } }
        return out
    }
    private val hole = Regex("""\{[A-Za-z0-9_.-]+\}""")
    /** The catalog's line for [key] with [args]; null for no key, a key this build has no words for, or a line left with a hole. */
    fun line(key: String, args: Map<String, Any> = emptyMap()): String? {
        if (key.isEmpty() || !Tr.has(key)) return null
        val text = Tr.keyed(key, args)
        return text.takeIf { it.isNotBlank() && it != key && !hole.containsMatchIn(it) }
    }
}

/** A press the hub offers on what it hands over: its id (sent back) and the catalog key of its words. */
data class DSaidAction(val id: String, val labelKey: String)
private fun saidActions(a: JSONArray?): List<DSaidAction> =
    if (a == null) emptyList() else (0 until a.length()).mapNotNull { i -> a.optJSONObject(i)?.let { DSaidAction(it.optString("id"), it.optString("label_key")) }?.takeIf { it.id.isNotEmpty() } }

/** The second-machine prompt (feature `secondmachine`, docs/PHONE-DATA.md): a machine was paired after the bot got its home, and the person
 *  is asked once whether the bot may run tools there. A Needs-you item: its sentence (two, a line break between them), what may be pressed,
 *  and a dim line saying where to change it later. [targetMid] goes back with the press and is never drawn. */
data class DSecondMachinePrompt(val labelKey: String, val hintKey: String, val args: Map<String, Any>, val targetMid: String, val actions: List<DSaidAction>, val revision: String) {
    /** The sentence; null when this build cannot say it whole: then nothing of the prompt is drawn. */
    fun text(): String? = HubSays.line(labelKey, args)
    fun hint(): String? = HubSays.line(hintKey)
    /** The buttons that have words here: id, label, primary (Allow). */
    fun buttons(): List<Triple<String, String, Boolean>> = actions.mapNotNull { a -> HubSays.line(a.labelKey)?.let { Triple(a.id, it, a.id == "allow_tools") } }
    /** Drawn only with its sentence and something to press. */
    val shown: Boolean get() = targetMid.isNotEmpty() && text() != null && buttons().isNotEmpty()
}
fun parseSecondMachinePrompt(o: JSONObject?): DSecondMachinePrompt? = o?.takeIf { it.optString("label_key").isNotEmpty() }?.let {
    DSecondMachinePrompt(it.str("label_key"), it.str("settings_hint_key"), HubSays.args(it.optJSONArray("args")), it.str("target_mid"), saidActions(it.optJSONArray("allowed_actions")), it.str("revision"))
}

/** A memory edited on two machines (feature `memconflicts`, present/mem_conflict.rs; `bot.memory.conflicts {uid}`): a Needs-you item that
 *  asks which version to keep. Its sentence, then one choice per machine: what that machine's version says (enough to choose by) and its
 *  button, "Keep the one from <machine>". [key] and a choice's [Choice.rn] go back with the press (`bot.memory.resolve`); the revision
 *  name is never drawn. Pure: MemConflictTest. */
data class DMemConflict(val key: String, val labelKey: String, val args: Map<String, Any>, val choices: List<Choice>) {
    /** One machine's version: [preview] its value as text, [at] when it was written (unix seconds or ms, 0 unknown), [keepKey]/[keepArgs] its button's words. */
    data class Choice(val rn: String, val machine: String, val at: Long, val preview: String, val keepKey: String, val keepArgs: Map<String, Any>) {
        fun keep(): String? = HubSays.line(keepKey, keepArgs)
        /** When it was written, as the phone writes a day and a time; null when the hub did not say. */
        fun time(locale: java.util.Locale = HubSays.locale, zone: java.util.TimeZone = java.util.TimeZone.getDefault()): String? =
            at.takeIf { it > 0 }?.let { HubSays.dateTime(if (it < 100_000_000_000L) it * 1000 else it, locale, zone) }
    }
    fun text(): String? = HubSays.line(labelKey, args)
    /** The choices that can be pressed: a revision to send and words for the button. */
    fun shownChoices(): List<Choice> = choices.filter { it.rn.isNotEmpty() && it.keep() != null }
    /** Drawn only with its sentence and at least two versions to choose between (one choice is no choice). */
    val shown: Boolean get() = key.isNotEmpty() && text() != null && shownChoices().size >= 2
    companion object {
        /** A version's value as text: a string as it is, nothing for null, anything else as its JSON. */
        fun preview(v: Any?): String = when (v) { null, JSONObject.NULL -> ""; is String -> v.trim(); else -> v.toString() }
        fun parse(o: JSONObject?): DMemConflict? {
            if (o == null || o.optString("key").isEmpty() || o.optString("label_key").isEmpty()) return null
            val acts = o.optJSONArray("allowed_actions"); val vs = o.optJSONArray("versions")
            val keeps = if (acts == null) emptyList() else (0 until acts.length()).mapNotNull { acts.optJSONObject(it) }
            val choices = if (vs == null) emptyList() else (0 until vs.length()).mapNotNull { vs.optJSONObject(it) }.map { v ->
                val rn = v.optString("rn"); val a = keeps.firstOrNull { it.optString("rn") == rn }
                Choice(rn, v.optJSONObject("machine")?.optString("name") ?: "", v.optLong("at"), preview(v.opt("value")), a?.optString("label_key") ?: "", HubSays.args(a?.optJSONArray("args")))
            }
            return DMemConflict(o.str("key"), o.str("label_key"), HubSays.args(o.optJSONArray("args")), choices)
        }
        fun list(a: JSONArray?): List<DMemConflict> = if (a == null) emptyList() else (0 until a.length()).mapNotNull { parse(a.optJSONObject(it)) }
    }
}

/** The Cloud VM's price before it is made (`costCard` on a Machines page row, docs/PHONE-DATA.md): one catalog line of two, broken where
 *  its second starts (what it is and costs; who bills). It states the price; the row's own button is the press. */
data class DCostCard(val labelKey: String, val args: Map<String, Any>) {
    /** The two lines (the second null when the catalog's line has one); null when the line cannot be said whole: nothing is drawn. */
    fun lines(): Pair<String, String?>? {
        val text = HubSays.line(labelKey, args) ?: return null
        val first = text.substringBefore('\n').trim(); val rest = text.substringAfter('\n', "").trim().replace('\n', ' ')
        return if (first.isEmpty()) null else first to rest.ifEmpty { null }
    }
}
fun parseCostCard(o: JSONObject?): DCostCard? = o?.takeIf { it.optString("label_key").isNotEmpty() }?.let { DCostCard(it.str("label_key"), HubSays.args(it.optJSONArray("args"))) }
fun parsePresence(o: JSONObject?): DPresence? = o?.takeIf { it.optString("bid").isNotEmpty() }?.let {
    val args = LinkedHashMap<String, Any>()
    it.optJSONArray("args")?.let { a -> for (i in 0 until a.length()) a.optJSONObject(i)?.let { x -> args[x.optString("k")] = presenceArg(x) } }
    val acts = it.optJSONArray("allowed_actions")?.let { a -> (0 until a.length()).mapNotNull { i -> a.optJSONObject(i)?.optString("id") } } ?: emptyList()
    val moveProgress = it.optJSONObject("move")?.let { m ->
        if (m.str("state") == "moving" && m.has("done") && m.has("total")) {
            val t = m.optInt("total", 0)
            if (t > 0) (m.optInt("done", 0).toFloat() / t.toFloat()).coerceIn(0f, 1f) else null
        } else null
    }
    DPresence(
        bid = it.str("bid"), name = it.str("name"),
        home = it.optJSONObject("home")?.let { h -> DPresenceHome(h.str("mid"), h.str("name"), h.str("kind"), h.optBoolean("here"), h.optBoolean("online", true)) },
        state = it.str("state"), labelKey = it.str("label_key"), args = args, tone = it.str("tone"),
        attention = it.optBoolean("attention"), actions = acts, revision = it.str("revision"),
        moveProgress = moveProgress,
    )
}

/** A file sent with a message (the composer's Choose a file): uploaded to the hub first (`POST /attach`), then told to the agent as an
 *  `[attachment: <path>]` line under the words, the desktop's way; the hub lists them back on the entry as `attached` (data/1). */
data class DAttachedFile(val name: String, val path: String) {
    companion object {
        /** The text sent: the words, then a blank line and one line per file (just the lines when there are no words). */
        fun join(text: String, files: List<DAttachedFile>): String =
            if (files.isEmpty()) text else text.trimEnd() + (if (text.isBlank()) "" else "\n\n") + files.joinToString("\n") { "[attachment: ${it.path}]" }
    }
}
