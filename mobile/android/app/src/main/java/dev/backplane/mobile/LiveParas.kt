package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

/** One row of a reply still being written. The hub cuts only between blocks, so each piece is drawn by itself: what stands is not parsed or
 *  drawn again when more comes, and a selection in it stays. */
data class LivePara(val id: String, val pieces: List<String>) {
    val length get() = pieces.sumOf { it.length }
}

/**
 * The finished paragraphs of the open thread's unfinished reply (hub feature `paras`, docs/PHONE-DATA.md). They are no entries: the thread cache,
 * find, reply, copy, delete and voice know the posted message alone. Main thread only.
 */
internal class LiveParas {
    var rows: List<LivePara> = emptyList(); private set
    var thread = ""; private set
    private var sub = 0
    private var asks = 0
    private var asking = 0 // the ask whose answer is awaited, 0 for none
    private val held = ArrayList<JSONObject>()

    /** The thread is being asked for; the number goes with the answer. Only the newest ask counts. */
    fun ask(id: String): Int {
        if (id != thread) clear()
        thread = id; held.clear(); asking = ++asks
        return asking
    }

    /** Everything that shows, as `thread.open` answers it. A push of the new subscription handled before this was called comes after it. */
    fun answer(ask: Int, newSub: Int, all: JSONArray?) {
        if (ask != asking) return
        asking = 0; sub = newSub
        rows = (0 until (all?.length() ?: 0)).mapNotNull { all?.optJSONObject(it) }
            .filter { it.optString("id").isNotEmpty() }.map { LivePara(it.optString("id"), listOf(it.optString("text"))) }
        val late = held.filter { it.optInt("sub") == newSub }; held.clear()
        late.forEach(::apply)
    }
    fun failed(ask: Int) { if (ask == asking) { asking = 0; held.clear() } }

    /** A `k:"paras"` push, or an `entry` push for its `paras` (the rows that still show beside the message). One without them changes nothing. */
    fun push(o: JSONObject) {
        if (o.optString("thread") != thread || thread.isEmpty()) return
        val s = o.optInt("sub")
        if (s != 0 && s == sub) apply(o) else if (asking != 0) held.add(o)
    }

    /** The thread was left, or the socket is gone. */
    fun clear() { rows = emptyList(); thread = ""; sub = 0; asking = 0; held.clear() }
    fun leave(id: String) { if (id == thread) clear() }

    private fun apply(o: JSONObject) {
        val ids = o.optJSONArray(if (o.optString("k") == "entry") "paras" else "ids")
        var next = rows
        if (ids != null) { val still = (0 until ids.length()).map { ids.optString(it) }.toSet(); next = next.filter { it.id in still } }
        val id = o.optString("id")
        if (o.optString("k") == "paras" && id.isNotEmpty()) {
            val at = next.indexOfFirst { it.id == id }
            if (o.has("text")) {
                val row = LivePara(id, listOf(o.optString("text")))
                next = if (at < 0) next + row else next.toMutableList().also { it[at] = row }
            } else if (at >= 0 && o.optString("append").isNotEmpty()) {
                next = next.toMutableList().also { it[at] = LivePara(id, it[at].pieces + o.optString("append")) }
            } // an append to a row not held: its start never came, so nothing until the message, not half a reply
        }
        if (next != rows) rows = next
    }
}
