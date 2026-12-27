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
    fun encode(): String = JSONObject().put("v", 1).put("items", JSONArray(items.map { JSONObject().put("hub", it.hub).put("thread", it.thread).put("text", it.text).put("clientId", it.clientId).also { o -> it.replyTo?.let { r -> o.put("replyTo", JSONObject(r)) }; o.put("voice", it.voice) } })).toString()
    override fun equals(other: Any?) = other is Outbox && other.items == items
    override fun hashCode() = items.hashCode()

    companion object {
        const val EDIT = "u-edit"
        const val REMOVE = "u-remove"
        fun isOwn(action: String) = action == EDIT || action == REMOVE
        /** what [encode] wrote; anything unreadable is an empty outbox */
        fun decode(s: String?): Outbox {
            if (s.isNullOrBlank()) return Outbox()
            val a = runCatching { JSONObject(s).optJSONArray("items") }.getOrNull() ?: return Outbox()
            return Outbox((0 until a.length()).mapNotNull { a.optJSONObject(it) }.mapNotNull { o ->
                val cid = o.optString("clientId"); val t = o.optString("thread")
                val r = o.optJSONObject("replyTo")?.let { j -> mapOf("id" to j.optString("id"), "text" to j.optString("text")).takeIf { m -> m.values.all { v -> v.isNotEmpty() } } }
                if (cid.isEmpty() || t.isEmpty()) null else OItem(o.optString("hub"), t, o.optString("text"), cid, r, o.opt("voice") as? String)
            })
        }
    }
}
