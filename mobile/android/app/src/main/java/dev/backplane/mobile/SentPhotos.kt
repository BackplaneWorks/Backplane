package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * Messages with pictures that were sent and are not posted yet, on disk: they outlive the app. One folder each, written whole under another name and
 * then renamed; gone when the hub has the message, says no, or is forgotten. Drafts are not kept. `dir` is no part of the phone's backups. (iOS: SentPhotos.swift.)
 */
class SentPhotos(private val dir: File, private val cap: Long = CAP) {
    /** `key`: where it goes up at the hub; null: the message carries it itself (an older hub). */
    class Picture(val key: String?, val name: String, val mime: String, val bytes: ByteArray)
    /** `words`: what the bubble shows; `text`: what is sent (with a line for each file). `older`: the Unsent texts of its thread that go before it. `voice`: the mark of a dictated one, as JSON. */
    class Message(val hub: String, val thread: String, val clientId: String, val words: String, val text: String, val at: Long, val pictures: List<Picture>,
        val replyTo: Map<String, String>? = null, val voice: String? = null, val files: List<DAttachedFile> = emptyList(), val older: List<String> = emptyList())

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
    fun drop(clientId: String) { File(dir, clientId).deleteRecursively() }
    /** null: of every hub. */
    fun forget(hub: String?) { if (hub == null) dir.deleteRecursively() else folders().forEach { if (meta(it)?.optString("hub") == hub) it.deleteRecursively() } }
    /** A hub's, in the order they were sent. What was cut off while it was written, or cannot be read, goes. */
    fun of(hub: String): List<Message> = folders().mapNotNull { f ->
        val o = meta(f) ?: run { f.deleteRecursively(); return@mapNotNull null }
        if (o.optString("hub") != hub) return@mapNotNull null
        read(f, o) ?: run { f.deleteRecursively(); null }
    }.sortedBy { it.at }

    fun one(clientId: String): Message? = File(dir, clientId).let { f -> meta(f)?.let { read(f, it) } }

    private fun folders() = dir.listFiles()?.filter { it.isDirectory } ?: emptyList()
    private fun held() = folders().sumOf { f -> f.listFiles()?.sumOf { it.length() } ?: 0L }
    private fun meta(f: File) = if (f.name.endsWith(TMP)) null else runCatching { JSONObject(File(f, META).readText()) }.getOrNull()
    private fun read(f: File, o: JSONObject): Message? = runCatching {
        fun <T> list(key: String, of: (JSONArray, Int) -> T) = o.getJSONArray(key).let { a -> (0 until a.length()).map { of(a, it) } }
        Message(o.getString("hub"), o.getString("thread"), f.name, o.getString("words"), o.getString("text"), o.getLong("at"),
            list("pictures") { a, i -> a.getJSONObject(i).let { p -> Picture(p.opt("key") as? String, p.getString("name"), p.getString("mime"), File(f, "$i").readBytes().also { check(it.size == p.getInt("bytes")) }) } },
            o.optJSONObject("replyTo")?.let { r -> r.keys().asSequence().associateWith { r.getString(it) } }, o.opt("voice") as? String,
            list("files") { a, i -> a.getJSONObject(i).let { DAttachedFile(it.getString("name"), it.getString("path")) } }, list("older") { a, i -> a.getString(i) })
    }.getOrNull()

    companion object {
        const val CAP = 50L * 1024 * 1024
        private const val TMP = ".tmp"
        private const val META = "message.json"
    }
}
