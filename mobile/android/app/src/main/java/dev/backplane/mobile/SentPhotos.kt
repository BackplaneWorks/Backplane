package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Messages with pictures that were sent and are not posted yet, on disk: they outlive the app. One folder each, written whole under another name and
 * then renamed; gone when the hub has the message or says no, when the person takes it back or removes it, and when the hub is forgotten. Drafts are not kept. `dir` is no part of the phone's backups. (iOS: SentPhotos.swift.)
 */
class SentPhotos(private val dir: File, private val cap: Long = CAP, private val now: () -> Long = System::currentTimeMillis) {
    /** `key`: where it goes up at the hub; null: the message carries it itself (an older hub). */
    class Picture(val key: String?, val name: String, val mime: String, val bytes: ByteArray)
    /** `words`: what the bubble shows; `text`: what is sent (with a line for each file). `older`: the Unsent texts of its thread that go before it. `voice`: the mark of a dictated one, as JSON. */
    /** `notSent`: given up, it waits for the person ("Not sent"); the others go on by themselves after a start. */
    class Message(val hub: String, val thread: String, val clientId: String, val words: String, val text: String, val at: Long, val pictures: List<Picture>,
        val replyTo: Map<String, String>? = null, val voice: String? = null, val files: List<DAttachedFile> = emptyList(), val older: List<String> = emptyList(), val notSent: Boolean = false)

    /** False: not kept (all of them together would be over the cap, or the disk said no); it is sent all the same. */
    fun keep(m: Message): Boolean {
        val to = File(dir, m.clientId); if (to.exists()) return true
        val tmp = File(dir, m.clientId + TMP)
        return try {
            if (held() + m.pictures.sumOf { it.bytes.size.toLong() } > cap) return false
            tmp.deleteRecursively(); if (!tmp.mkdirs()) return false
            m.pictures.forEachIndexed { i, p -> File(tmp, "$i").writeBytes(p.bytes) }
            File(tmp, META).writeText(JSONObject().put("hub", m.hub).put("thread", m.thread).put("words", m.words).put("text", m.text).put("at", m.at)
                .put("replyTo", m.replyTo?.let { JSONObject(it) }).put("voice", m.voice).put("older", JSONArray(m.older))
                .put("files", JSONArray(m.files.map { JSONObject().put("name", it.name).put("path", it.path) }))
                .put("pictures", JSONArray(m.pictures.map { JSONObject().put("key", it.key).put("name", it.name).put("mime", it.mime).put("bytes", it.bytes.size) })).toString())
            tmp.renameTo(to).also { if (!it) tmp.deleteRecursively() }
        } catch (_: java.io.IOException) { tmp.deleteRecursively(); false }
    }
    /** It ended as "Not sent", or the person said Retry. */
    fun notSent(clientId: String, on: Boolean) { File(dir, "$clientId/$NOT_SENT").let { f -> runCatching { if (!on) f.delete() else if (File(dir, clientId).isDirectory) f.createNewFile() } } }
    fun drop(clientId: String) { File(dir, clientId).deleteRecursively() }
    /** null: of every hub. */
    fun forget(hub: String?) { if (hub == null) dir.deleteRecursively() else folders().forEach { if (meta(it)?.optString("hub") == hub) it.deleteRecursively() } }
    /** A hub's, in the order they were sent. Skip incomplete messages. A later read may get the whole message back. */
    fun of(hub: String): List<Message> = folders().mapNotNull { f ->
        val o = meta(f) ?: return@mapNotNull null
        if (o.optString("hub") != hub) return@mapNotNull null
        read(f, o)
    }.sortedBy { it.at }

    fun one(clientId: String): Message? = File(dir, clientId).let { f -> meta(f)?.let { read(f, it) } }

    // Age is measured from the folder, never from reading a message. A failed stat has no age.
    private fun older(f: File, days: Int) = f.lastModified().let { it > 0 && now() - it > days * 86_400_000L }
    private fun folders() = dir.listFiles()?.filter { f ->
        if (!f.isDirectory) false
        else if (f.name.endsWith(TMP) && older(f, 1)) { f.deleteRecursively(); false }
        else true
    } ?: emptyList()
    // Keep even a damaged message, but after two weeks only complete messages use the allowance.
    private fun held() = folders().sumOf { f ->
        if (older(f, 14) && one(f.name) == null) 0L else f.listFiles()?.sumOf { it.length() } ?: 0L
    }
    private fun meta(f: File) = if (f.name.endsWith(TMP)) null else runCatching { JSONObject(File(f, META).readText()) }.getOrNull()
    private fun read(f: File, o: JSONObject): Message? = runCatching {
        fun <T> list(key: String, of: (JSONArray, Int) -> T) = o.getJSONArray(key).let { a -> (0 until a.length()).map { of(a, it) } }
        Message(o.getString("hub"), o.getString("thread"), f.name, o.getString("words"), o.getString("text"), o.getLong("at"),
            list("pictures") { a, i -> a.getJSONObject(i).let { p -> Picture(p.opt("key") as? String, p.getString("name"), p.getString("mime"), File(f, "$i").readBytes().also { check(it.size == p.getInt("bytes")) }) } },
            o.optJSONObject("replyTo")?.let { r -> r.keys().asSequence().associateWith { r.getString(it) } }, o.opt("voice") as? String,
            list("files") { a, i -> a.getJSONObject(i).let { DAttachedFile(it.getString("name"), it.getString("path")) } }, list("older") { a, i -> a.getString(i) }, File(f, NOT_SENT).exists())
    }.getOrNull()

    companion object {
        const val CAP = 50L * 1024 * 1024
        private const val TMP = ".tmp"
        private const val META = "message.json"
        private const val NOT_SENT = "not-sent"
    }
}
