package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

// A box drawn in Select: the hub says what is in it, the page lights it, and its lines go into the thread's message.

/** What a box holds: the pieces to light, its names for the person, and the lines an agent reads (the iPhone's DesignSelection.block). */
internal data class Boxed(val names: List<String>, val lit: List<String>, val block: String) {
    val title: String get() = if (names.size > 4) names.take(4).joinToString(", ") + " +${names.size - 4}" else names.joinToString(", ")
    companion object {
        private const val MOST = 60
        private fun list(a: JSONArray?) = if (a == null) emptyList() else (0 until a.length()).map { a.optString(it) }
        private fun line(s: String) = s.map { if (it.isISOControl()) ' ' else if (it == '[') '(' else if (it == ']') ')' else it }.joinToString("").take(200)
        private fun block(head: String, facts: List<Pair<String, List<String>>>, tail: List<String>): String =
            (listOf(head) + facts.filter { it.second.isNotEmpty() }.map { (n, xs) -> "$n: " + xs.take(MOST).joinToString(", ", transform = ::line) + if (xs.size > MOST) " (+${xs.size - MOST} more)" else "" } + tail +
                (if (facts.all { it.second.isEmpty() }) listOf("nothing is in the box") else emptyList())).joinToString("\n")
        fun plot(r: JSONObject, kind: String, file: String, box: MarkRect): Boxed {
            val refs = list(r.optJSONArray("refs")); val symbols = list(r.optJSONArray("symbols")); val labels = list(r.optJSONArray("labels")); val nets = list(r.optJSONArray("nets"))
            val parts = refs.ifEmpty { symbols }.sortedBy { it.startsWith("#") }
            val facts = listOf("refs" to refs, "symbols" to symbols.filter { it !in refs }, "labels" to labels, "nets" to nets, "pins" to list(r.optJSONArray("pins")), "tracks" to list(r.optJSONArray("tracks")), "vias" to list(r.optJSONArray("vias")))
            val at = r.optJSONArray("matches"); val n = MarkupWords::number
            return Boxed(parts.ifEmpty { labels.ifEmpty { nets } }, (0 until (at?.length() ?: 0)).mapNotNull { at!!.optJSONArray(it) }.map { "${it.optInt(0)},${it.optInt(1)}" }.distinct(),
                block("[selection: $kind ${line(file)}]", facts, listOf("box: ${n(box.l)},${n(box.t)} → ${n(box.r)},${n(box.b)} mm") + if (r.optBoolean("truncated")) listOf("(the list is cut: the box holds more)") else emptyList()))
        }
        fun model(r: JSONObject, file: String, hidden: Set<Int>): Boxed {
            val a = r.optJSONArray("hit_bodies"); val bodies = (0 until (a?.length() ?: 0)).map { a!!.optInt(it) }.filter { it !in hidden }
            return Boxed(bodies.map { Msg.viewer_c_body_n("${it + 1}") }, emptyList(), block("[selection: mech ${line(file)}]", listOf("mesh bodies" to bodies.map { "Body ${it + 1}" }), emptyList()))
        }
    }
}

internal fun canMark(thread: DThread) = !thread.id.startsWith("project-home-") && DataClient.threads.any { it.id == thread.id }
internal fun shownFile(path: String, kind: String, root: String): String = path.removePrefix("$root/").ifEmpty { kind }

/** The page's hand, and the marks of the file on show. */
@Composable
internal fun rememberHand(thread: String, key: String, page: String): MarkHand {
    val hand = remember(thread, page) { MarkHand() }
    hand.draft = if (key.isEmpty()) null else MarkDraft.all.getOrPut("$thread\u0000$key") { MarkDraft() }
    return hand
}

internal suspend fun boxPlot(hand: MarkHand, r: MarkRect, kind: String, key: String, file: String, layers: DataClient.Layers?): Boxed? {
    val v = hand.surface?.lens(null) ?: return null
    val a = v.mm(Pt(r.l, r.t)); val b = v.mm(Pt(r.r, r.b))
    val p = JSONObject().put("key", key).put("min_x", a.x.toDouble()).put("min_y", a.y.toDouble()).put("max_x", b.x.toDouble()).put("max_y", b.y.toDouble())
    layers?.off?.takeIf { it != 0 }?.let { p.put("layer_bits", it.inv().toLong() and 0xffffffffL) }
    return runCatching { Boxed.plot(DataClient.call("viewer.box_select", p), kind, file, MarkRect(a.x, a.y, b.x, b.y)) }.getOrNull()
}
internal suspend fun boxModel(hand: MarkHand, r: MarkRect, key: String, file: String): Boxed? {
    val s = hand.surface ?: return null; val v = hand.surface?.let { MarkView(it.width / it.dp, it.height / it.dp, 0f, 0f, 1f) } ?: return null
    // the hub's depth runs 0..1 (the iPhone's Metal), OpenGL's -1..1
    val m = s.renderer.orbit.mvp(s.width.toFloat() / maxOf(s.height, 1)); for (c in 0..3) m[c * 4 + 2] = (m[c * 4 + 2] + m[c * 4 + 3]) / 2
    val p = JSONObject().put("key", key).put("camera_pose", JSONArray(m.map { it.toDouble() }))
        .put("min_x", (r.l / v.w * 2 - 1).toDouble()).put("max_x", (r.r / v.w * 2 - 1).toDouble()).put("min_y", (1 - r.b / v.h * 2).toDouble()).put("max_y", (1 - r.t / v.h * 2).toDouble())
    return runCatching { Boxed.model(DataClient.call("viewer.mech_select", p), file, s.renderer.hiddenBodies) }.getOrNull()
}

/** What the box holds, and into the message with it. */
@Composable
internal fun BoxedCard(b: Boxed, thread: String, modifier: Modifier, close: () -> Unit) {
    var put by remember(b) { mutableStateOf(false) }
    Row(modifier.fillMaxWidth().padding(8.dp).clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(start = 12.dp).testTag("viewer.boxed"), verticalAlignment = Alignment.CenterVertically) {
        DMono(b.title.ifEmpty { Msg.viewer_box_none }, dcs.onSurface, 13, Modifier.weight(1f).padding(vertical = 10.dp), lines = 2)
        DBtn(if (put) "✓" else Msg.viewer_box_attach, true, enabled = !put, modifier = Modifier.testTag("viewer.boxed.attach")) { DataClient.backToDraft(thread, b.block); put = true }
        Box(Modifier.size(48.dp).clickable(onClick = close).semantics { contentDescription = Msg.common_close }, contentAlignment = Alignment.Center) { Icon(Icons.Filled.Close, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp)) }
    }
}
