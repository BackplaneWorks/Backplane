package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

/** One message this phone could not hand to its hub: the socket was down. `hub` is the pairing key it was written to. */
/** `voice`: the mark of a dictated one, as JSON. `replyTo`: the message it answers, as `message.send` takes it (`{id, text}`, feature `reply`); null for a plain message (and in an older outbox file). */
data class OItem(val hub: String, val thread: String, val text: String, val clientId: String, val replyTo: Map<String, String>? = null, val voice: String? = null) {
    /** What `message.send` takes, the same at every try: by its clientId the hub knows a message it has posted already. */
    fun request(): JSONObject = JSONObject().put("thread", thread).put("text", text).put("clientId", clientId).also { p ->
        replyTo?.let { r -> p.put("replyTo", JSONObject(r)) }
        voice?.let { v -> runCatching { JSONObject(v) }.getOrNull() }?.let { v -> p.put("voice", v) }
    }
}

/**
 * The phone's outbox (docs/PHONE-DATA.md, `thread.queue`): messages written while the data socket was down, kept on disk, drawn in the
 * queue strip as `Unsent` rows with Edit and Remove of the phone's own (`u-edit` / `u-remove`, never sent to the hub), and sent in the
 * order written once connected, each with its clientId (`message.send` with a clientId posts once, so a repeated send is one message).
 * A text sent while connected is here too until the hub has answered, so it outlives the app; `going` are those: their bubble stands in the thread,
 * so they have no row and do not go a second time.
 * A value: every change answers a new Outbox. (iOS: Outbox.swift.)
 */
class Outbox(val items: List<OItem> = emptyList()) {
    fun push(hub: String, thread: String, text: String, clientId: String, replyTo: Map<String, String>? = null, voice: String? = null): Outbox =
        if (items.any { it.clientId == clientId }) this else Outbox(items + OItem(hub, thread, text, clientId, replyTo, voice))
    fun remove(clientId: String): Outbox = Outbox(items.filter { it.clientId != clientId })
    /** the hub answered ok: it is posted */
    fun sent(clientId: String): Outbox = remove(clientId)
    fun item(clientId: String): OItem? = items.firstOrNull { it.clientId == clientId }
    fun has(hub: String, thread: String): Boolean = items.any { it.hub == hub && it.thread == thread }
    /** a hub that was forgotten: its messages go nowhere any more */
    fun forget(hub: String): Outbox = Outbox(items.filter { it.hub != hub })
    /** the oldest message waiting for this hub: the next to send. `behind`: threads where a message with pictures still goes first */
    fun next(hub: String, behind: Set<String> = emptySet(), going: Set<String> = emptySet()): OItem? = items.firstOrNull { it.hub == hub && it.thread !in behind && it.clientId !in going }
    /** the strip's rows for a thread, oldest first */
    fun rows(hub: String, thread: String, going: Set<String> = emptySet()): List<QRow> = items.filter { it.hub == hub && it.thread == thread && it.clientId !in going }.map {
        QRow(it.clientId, "Unsent", it.text.lineSequence().firstOrNull { l -> l.isNotBlank() }?.trim() ?: "", listOf(QButton("Edit", EDIT, it.clientId), QButton("Remove", REMOVE, it.clientId)))
    }
    /** Disk rows precede new sends. The current copy wins a clientId collision. */
    fun restored(disk: Outbox, forgotten: Set<String>): Outbox {
        val seen = items.mapTo(HashSet()) { it.clientId }
        return Outbox(disk.items.filter { it.hub !in forgotten && seen.add(it.clientId) } + items)
    }
    fun encode(): String = JSONObject().put("v", 1).put("items", JSONArray(items.map { JSONObject().put("hub", it.hub).put("thread", it.thread).put("text", it.text).put("clientId", it.clientId).also { o -> it.replyTo?.let { r -> o.put("replyTo", JSONObject(r)) }; o.put("voice", it.voice) } })).toString()
    override fun equals(other: Any?) = other is Outbox && other.items == items
    override fun hashCode() = items.hashCode()

    companion object {
        const val EDIT = "u-edit"
        const val REMOVE = "u-remove"
        fun isOwn(action: String) = action == EDIT || action == REMOVE
        /** words that come back to a draft: under what it holds */
        fun draft(held: String, adding: String): String = if (held.isBlank()) adding else held.trimEnd() + "\n\n" + adding
        /** Null means even moving the unreadable original failed. Do not replace it. */
        fun readFile(file: java.io.File, partial: (Boolean) -> Unit = {}): Outbox? {
            val source = file.toPath()
            val backup = source.resolveSibling(file.name + ".unreadable-" + java.util.UUID.randomUUID())
            return try {
                val raw = java.nio.file.Files.readAllBytes(source).toString(Charsets.UTF_8)
                val rows = JSONObject(raw).getJSONArray("items")
                val good = decode(raw)
                if (good.items.size != rows.length()) {
                    require(good.items.isNotEmpty())
                    // Only replace the mixed file once its original bytes are safe.
                    partial(runCatching { java.nio.file.Files.copy(source, backup) }.isSuccess)
                }
                good
            } catch (_: java.nio.file.NoSuchFileException) { Outbox() }
            catch (_: Exception) {
                runCatching {
                    java.nio.file.Files.move(source, backup)
                    Outbox()
                }.getOrNull()
            }
        }
        /** what [encode] wrote; anything unreadable is an empty outbox */
        fun decode(s: String?): Outbox {
            if (s.isNullOrBlank()) return Outbox()
            val a = runCatching { JSONObject(s).optJSONArray("items") }.getOrNull() ?: return Outbox()
            return Outbox((0 until a.length()).mapNotNull { a.optJSONObject(it) }.mapNotNull { o ->
                val cid = o.optString("clientId"); val t = o.optString("thread")
                val r = o.optJSONObject("replyTo")?.let { j -> mapOf("id" to j.optString("id"), "text" to j.optString("text")).takeIf { m -> m.values.all { v -> v.isNotEmpty() } } }
                if (cid.isEmpty() || t.isEmpty() || o.opt("text") !is String) null else OItem(o.optString("hub"), t, o.optString("text"), cid, r, o.opt("voice") as? String)
            })
        }
    }
}

/** Draft keys of the text fields that belong to no thread (a new thread's text, a room's post): the computer, a space, what is written. Pure (test: OutboxTest). */
object BoxDraft {
    fun key(hub: String, what: String) = "$hub $what"
    /** what is typed as the answer to an agent's question */
    fun ask(thread: String, ask: String) = "ask/$thread/$ask"
    /** where the words go when their question is closed: with it when it was answered; else to the thread's empty message field, or they stay ("" is the hub's word for no answer: it restarted, or somebody dismissed it) */
    enum class Closed { GONE, FIELD, STAY }
    fun closed(answered: String?, field: String) = when { !answered.isNullOrEmpty() -> Closed.GONE; field.isBlank() -> Closed.FIELD; else -> Closed.STAY }
    /** The answers kept for `thread` whose question its page does not show (`shown`, their ids): it was closed while this phone was away, and the hub sends only
     *  open ones. A linked computer's thread (`~`) never lists its questions, so nothing is known there. */
    fun closedAway(hub: String, thread: String, shown: Collection<String>, keys: Collection<String>): List<String> {
        val own = key(hub, ask(thread, ""))
        return if ('~' in thread) emptyList() else keys.filter { it.startsWith(own) && it.removePrefix(own) !in shown }.sorted()
    }
    /** the ones of `hub` among all draft keys: they go when it is forgotten (a thread's draft has no space in its key) */
    fun of(hub: String, keys: Collection<String>) = keys.filter { it.startsWith("$hub ") }
    /** `thread.create`'s clientId: made at the first Start and kept beside the text until the thread is there, so a Start pressed again after a lost
     *  answer, also in an app started anew, names the thread already made. Also whether `pics` (the pictures' sizes) are the first Start's. */
    fun start(box: String, pics: List<Int>, get: (String) -> String, put: (String, String) -> Unit, fresh: () -> String): Pair<String, Boolean> {
        val kept = get(idKey(box)).ifEmpty { (fresh() + " " + pics.joinToString(",")).also { put(idKey(box), it) } }
        return kept.substringBefore(' ') to (kept.substringAfter(' ') == pics.joinToString(","))
    }
    fun idKey(box: String) = "$box id"
    /** the person took every word out: what is typed next is another thread, so the id goes; not while a Start is on its way (its answer decides) */
    fun emptied(old: String, new: String, starting: Boolean) = old.isNotEmpty() && new.isEmpty() && !starting
    /** the hub made this thread at an earlier Start, with `first` as its message (null: it was made now): the words it has not got, for its draft */
    fun left(text: String, first: String?): String? = text.trim().takeIf { first != null && it.isNotEmpty() && it != first.trim() }
    /** what New thread still says of a failed Start: that there was no line (`offline`) goes once there is one again, any other reason stays */
    fun still(err: String, offline: String, online: Boolean) = if (online && err == offline) "" else err
    /** where a pressed Start waits ([StartWait]): among the drafts, beside its text, so it goes with them when the computer is forgotten */
    fun waitKey(box: String) = "$box wait"
    fun waiting(hub: String, keys: Collection<String>) = of(hub, keys).filter { it.endsWith(" wait") }.map { it.removeSuffix(" wait") }
}

/**
 * A pressed Start the hub has not answered yet (New thread), kept beside its text and id ([BoxDraft]). It goes by itself when the phone is connected, until the
 * person takes it back or changes anything, or it is too old: then the page asks. `at`: when it was pressed, by this phone's clock. `mark`: the pairing it was
 * pressed for, as a hash; a computer paired anew at the same address is another one. `pics`: its pictures' sizes; they are in memory only, so an app started
 * anew has them no more. `left`: it was on its way once, so the thread may be there. Pure (test: OutboxTest; iOS: Outbox.swift).
 */
data class StartWait(val at: Long, val mark: String, val project: String, val choice: DNewThreadChoice, val pics: List<Int>, val left: Boolean) {
    /** May it go without being asked? `once`: this hub answers a repeated Start with the thread already made (feature `startOnce`); an older one could make a second,
     *  and so could another machine (`~` in the project: it is made there), whose version this hub does not say. */
    fun goes(now: Long, mark: String, pics: List<Int>, once: Boolean) = now in at..at + FOR && mark == this.mark && pics == this.pics && (!left || (once && '~' !in project))
    fun encode(): String = JSONObject().put("at", at).put("mark", mark).put("project", project).put("choice", choice.into(JSONObject())).put("pics", JSONArray(pics)).put("left", left).toString()
    companion object {
        /** how long it goes by itself, ms: half an hour */
        const val FOR = 30 * 60_000L
        fun decode(s: String): StartWait? = if (s.isEmpty()) null else runCatching {
            val o = JSONObject(s); val c = o.getJSONObject("choice"); val p = o.getJSONArray("pics"); fun f(k: String) = if (c.has(k)) c.getString(k) else null
            StartWait(o.getLong("at"), o.getString("mark"), o.getString("project"), DNewThreadChoice(f("provider"), f("model"), f("effort"), f("runtime"), f("speed")), (0 until p.length()).map { p.getInt(it) }, o.getBoolean("left"))
        }.getOrNull()
    }
}
