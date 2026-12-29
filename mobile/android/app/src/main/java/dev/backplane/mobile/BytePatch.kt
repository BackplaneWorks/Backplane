package dev.backplane.mobile

import org.json.JSONArray
import org.json.JSONObject

/** What the hub sends in place of bytes this phone holds nearly all of (docs/PHONE-DATA.md, Byte patches): copies out of them and new bytes.
 *  Nothing here knows what the bytes mean, and they are used only when the hash of the whole is right. */
object BytePatch {
    /** The name both sides give bytes: FNV-1a, 64 bits, 16 hex digits (the hub's `bytepatch::id`, a 3D model's id). */
    fun id(b: ByteArray): String = PlotMesh.id(b)

    /** `ops`: an offset and a length (two numbers) of `held`, or new bytes (a string, a byte array). Null: not a patch of these bytes, or not `hash`. */
    fun apply(held: ByteArray, ops: List<Any?>, hash: String): ByteArray? {
        val out = java.io.ByteArrayOutputStream(held.size + 1024)
        var i = 0
        while (i < ops.size) {
            when (val x = ops[i++]) {
                is String -> x.toByteArray().let { out.write(it, 0, it.size) }
                is ByteArray -> out.write(x, 0, x.size)
                is Number -> {
                    val at = x.toLong(); val n = (ops.getOrNull(i++) as? Number)?.toLong() ?: return null
                    if (at < 0 || n < 0 || at > held.size || n > held.size - at || out.size() + n > MOST) return null
                    out.write(held, at.toInt(), n.toInt())
                }
                else -> return null
            }
        }
        return out.toByteArray().takeIf { id(it) == hash }
    }
    private const val MOST = 64 shl 20

    /** The result's own text in a reply's frame, as the hub wrote it; null for a frame of another form. */
    fun result(frame: String, id: Int): String? {
        val head = "{\"t\":\"reply\",\"id\":$id,\"ok\":true,\"result\":"
        return if (frame.startsWith(head) && frame.endsWith("}")) frame.substring(head.length, frame.length - 1) else null
    }
}

/** The frame of the 3D model received last, so that the next one can be a patch of it. For one thread. */
class HeldModel {
    private var key = ""
    private var frame: ByteArray? = null
    fun clear() { key = ""; frame = null }
    /** The frame to read in place of `b` (`o` is what it holds): itself, or the whole one its patch gives. Null: the patch does not fit;
     *  it is dropped, and the whole model is to be asked for. */
    @Suppress("UNCHECKED_CAST")
    fun take(b: ByteArray, o: Map<String, Any?>): ByteArray? {
        val of = o["key"] as? String ?: ""
        val ops = o["patch"] as? List<Any?>
        if (ops == null) { if (PlotStore.isModel(o)) { key = of; frame = b }; return b }
        if (key != of) return null
        frame = frame?.let { BytePatch.apply(it, ops, o["hash"] as? String ?: "") }
        return frame
    }
}

/** A reply that is read again and again (the sidebar's sections), held as the hub sent it so that the next one can be a patch of it. */
class HeldReply {
    private var held: ByteArray? = null

    /** `ask`: the request, with `have` (the name of the reply held, "" for none): the result and its text. A patch that does not fit is
     *  forgotten and the whole asked for, once. An older hub sends the whole each time. Main thread. */
    suspend fun read(ask: suspend (have: String) -> Pair<JSONObject, String?>): JSONObject {
        val base = held
        val (r, text) = ask(base?.let { BytePatch.id(it) } ?: "")
        val ops = r.optJSONArray("patch") ?: return whole(r, text)
        val b = base?.let { BytePatch.apply(it, list(ops), r.optString("hash")) }
        val o = b?.let { runCatching { JSONObject(String(it, Charsets.UTF_8)) }.getOrNull() }
        if (o != null) { held = b; return o }
        held = null
        val (again, all) = ask("")
        if (again.has("patch")) throw IllegalStateException("a patch of nothing")
        return whole(again, all)
    }
    private fun whole(r: JSONObject, text: String?): JSONObject { held = text?.toByteArray(); return r }
    private fun list(a: JSONArray) = List(a.length()) { a.get(it) }
}
