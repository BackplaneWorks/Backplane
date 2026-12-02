package dev.backplane.mobile

/**
 * Delete message on the phone (docs/PHONE-DATA.md, feature `delete`): which messages and room posts offer it in their long-press menu, what the
 * hub is sent, and what an open thread does with the hub's `entry.removed`. The app asks first (a dialog); the hub decides and says why not
 * (a reply still being written, a message of the running turn). Pure (test: MessageDeleteTest). iOS: MessageDelete.swift; desktop: screens/msgdel.rs.
 */
object MessageDelete {
    /** a logged message of the person's or an agent's: not the reply being streamed, not one still sending, no tool row, ask or note */
    fun of(id: String, kind: String, live: Boolean = false, sending: Boolean = false): Boolean =
        (kind == "user" || kind == "assistant") && !live && !sending && id.isNotEmpty() && !id.startsWith("local:") && !id.startsWith("live:") && !id.startsWith("@")
    /** a room's post of the person's or a bot's, in a room of this hub (a guard's own note, `hub`, stays) */
    fun post(room: String, id: String, from: String): Boolean = room.isNotEmpty() && !room.contains('~') && id.isNotEmpty() && from != "hub"
    /** `message.delete` */
    fun param(thread: String, id: String): Map<String, String> = mapOf("thread" to thread, "id" to id)
    /** `room.post.delete` */
    fun postParam(room: String, id: String): Map<String, String> = mapOf("room" to room, "id" to id)
    /** the entries without the one the hub removed; the same list when it was not there */
    fun <T> without(l: List<T>, id: String, idOf: (T) -> String): List<T> { val n = l.filter { idOf(it) != id }; return if (n.size == l.size) l else n }
}
