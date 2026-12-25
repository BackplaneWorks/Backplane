package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.inset
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.roundToInt

// Usage over time (feature "accounts.usage"; docs/PHONE-DATA.md): a smooth line for each account in each limit window and each provider's tokens, on top of Settings, Accounts.
// The hub decides which lines go together, their colours, the ticks, the curve's slopes, the resets, the pace and its words (native/host/src/settings/usage_history.rs); the phone
// draws. A finger drawn along the chart reads every line at one moment, and the rows under it say what they were then. The same chart as the iOS app's UsageChart.swift.

/** A reading: when (epoch seconds), how much, the curve's slope there (an hour), and how much of it the hour (a day for a long window) before it added. */
internal data class UPt(val t: Double, val y: Double, val m: Double, val d: Double)
internal data class USeg(val reset: Long, val pts: List<UPt>)
internal data class USeries(
    val ids: List<String>, val provider: String, val name: String, val who: String, val window: String, val slot: Int, val main: Boolean, val text: String, val tone: String,
    val resets: String, val pace: String, val note: String, val runsOut: Boolean, val reset: Long, val segs: List<USeg>, val resetsAt: List<Double>, val proj: List<Pair<Double, Double>>,
)
internal data class UGroup(
    val id: String, val label: String, val tokens: Boolean, val step: Double, val max: Double, val yticks: List<Pair<Double, String>>, val from: Double, val to: Double,
    val xticks: List<Pair<Double, String>>, val series: List<USeries>,
) {
    fun across(t: Double): Float = ((t - from) / (to - from)).toFloat()
    /** How near a line's end or a lone reading a finger has to be to read it: ten minutes, or the two hundredth of a long chart. In the middle of a gap nothing is read. */
    val near get() = max((to - from) / 200, 600.0)
}
/** What a line says at a moment. */
internal data class USaid(val y: Double, val d: Double, val reset: Long, val ahead: Boolean)
internal data class UChart(val now: Double, val frame: String, val frames: List<String>, val tz: List<Pair<Double, Long>>, val groups: List<UGroup>, val hint: String, val filling: Boolean = false)

internal object Usage {
    private fun <T> JSONArray?.all(f: (Any) -> T?): List<T> = if (this == null) emptyList() else (0 until length()).mapNotNull { f(get(it)) }
    private fun words(a: JSONArray?) = a.all { p -> (p as? JSONArray)?.let { it.optDouble(0, 0.0) to it.optString(1) } }
    private fun nums(a: JSONArray?) = a.all { p -> (p as? JSONArray)?.let { it.optDouble(0, 0.0) to it.optDouble(1, 0.0) } }

    /** The charts of a hub's answer; null from one that has none. */
    fun parse(v: JSONObject): UChart? {
        val groups = v.optJSONArray("groups") ?: return null
        return UChart(v.optDouble("now", 0.0), v.optString("frame"), v.optJSONArray("frames").all { it as? String }, nums(v.optJSONArray("tz")).map { it.first to it.second.toLong() }, groups.all { x ->
            val g = x as? JSONObject ?: return@all null; val from = g.optDouble("from", 0.0)
            UGroup(g.optString("id"), g.optString("label"), g.optString("unit") == "tokens", g.optDouble("step", 0.0), g.optDouble("max", 100.0).takeIf { it > 0 } ?: 100.0, words(g.optJSONArray("yticks")), from,
                max(g.optDouble("to", 0.0), from + 1), words(g.optJSONArray("xticks")), g.optJSONArray("series").all { y ->
                    val s = y as? JSONObject ?: return@all null
                    USeries(s.optJSONArray("ids").all { it as? String }, s.optString("provider"), s.optString("name"), s.optString("who"), s.optString("window"), s.optInt("slot", 255), s.optBoolean("main"), s.optString("text"),
                        s.optString("tone"), s.optString("resets"), s.optString("pace"), s.optString("note"), s.optLong("out_at") > 0, s.optLong("reset"),
                        s.optJSONArray("segs").all { q -> (q as? JSONObject)?.let { USeg(it.optLong("reset"), it.optJSONArray("pts").all { p -> (p as? JSONArray)?.let { a -> UPt(from + a.optDouble(0, 0.0), a.optDouble(1, 0.0), a.optDouble(2, 0.0), a.optDouble(3, 0.0)) } }) } }.filter { it.pts.isNotEmpty() },
                        s.optJSONArray("resets_at").all { (it as? Number)?.toDouble() }, nums(s.optJSONArray("proj")))
                }.filter { it.ids.isNotEmpty() })
        }.filter { it.series.isNotEmpty() }, v.optString("hint"), v.optBoolean("filling"))
    }

    /** The line's value at `t`: the curve's between two readings, the projection's after the last one, null in a gap; a lone reading or a line's end answers from `near` seconds away. */
    fun at(s: USeries, t: Double, near: Double): USaid? {
        val last = s.segs.lastOrNull()?.pts?.last()?.t
        if (last == null || t > last) for (i in 1 until s.proj.size) {
            val (a, ya) = s.proj[i - 1]; val (b, yb) = s.proj[i]
            if (t in a..b) return USaid(ya + (yb - ya) * (if (b > a) (t - a) / (b - a) else 1.0), 0.0, s.reset, true)
        }
        for (seg in s.segs) {
            val i = seg.pts.indexOfFirst { it.t > t }
            if (i > 0) {
                val a = seg.pts[i - 1]; val b = seg.pts[i]; val h = (b.t - a.t) / 3600; val u = (t - a.t) / (b.t - a.t); val v = 1 - u
                return USaid(v * v * v * a.y + 3 * v * v * u * (a.y + a.m * h / 3) + 3 * v * u * u * (b.y - b.m * h / 3) + u * u * u * b.y, if (u < .5) a.d else b.d, seg.reset, false)
            }
        }
        return s.segs.flatMap { g -> listOf(g.pts.first(), g.pts.last()).map { it to g.reset } }.filter { abs(it.first.t - t) <= near }.minByOrNull { abs(it.first.t - t) }?.let { (p, r) -> USaid(p.y, p.d, r, false) }
    }
    /** The moment a finger at `t` reads: tokens are counts of whole steps, so the nearest step's (or the one still running). */
    fun moment(g: UGroup, t: Double, now: Double): Double = if (!g.tokens) t else (g.series.flatMap { s -> s.segs.flatMap { q -> q.pts.map { it.t } } } + now).minByOrNull { abs(it - t) } ?: t

    private fun zone(c: UChart, t: Double): Long = (c.tz.lastOrNull { t >= it.first } ?: c.tz.firstOrNull())?.second ?: 0
    fun hour(c: UChart, t: Double): String { val s = Math.floorMod(t.toLong() + zone(c, t), 86_400L); return "%02d:%02d".format(java.util.Locale.ROOT, s / 3600, s % 3600 / 60) }
    /** "Dec 24 14:35", in the hub's zone, the one its ticks are in. */
    fun clock(c: UChart, t: Double): String {
        val d = java.util.Calendar.getInstance(java.util.TimeZone.getTimeZone("UTC")).apply { timeInMillis = (t.toLong() + zone(c, t)) * 1000 }
        return "${listOf("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")[d.get(java.util.Calendar.MONTH)]} ${d.get(java.util.Calendar.DAY_OF_MONTH)} ${hour(c, t)}"
    }
    /** The end of a step near `t`: steps are even by the hub's clock, so the one a clock change falls in is an hour longer or shorter than the others. */
    private fun edge(c: UChart, g: UGroup, t: Double): Double { val l = t + zone(c, t); val step = max(g.step, 1.0); return t + Math.round(l / step) * step - l }
    /** The moment read, or for a count of tokens the whole step it is of; `now` the word for the step still running. */
    fun head(c: UChart, g: UGroup, t: Double, now: String): String = if (!g.tokens) clock(c, t) else if (t < c.now) "${clock(c, edge(c, g, t - g.step / 2))} – ${hour(c, edge(c, g, t + g.step / 2))}"
        else "${clock(c, edge(c, g, c.now - Math.floorMod(c.now.toLong() + zone(c, c.now), max(g.step.toLong(), 1))))} – $now"
    private fun r1(n: Double) = (n * 10).roundToInt() / 10.0
    private fun short(n: Double) = r1(n).let { if (it % 1.0 == 0.0) it.toInt().toString() else it.toString() }
    fun human(n: Double): String = if (n >= 1e9) short(n / 1e9) + "B" else if (n >= 1e6) short(n / 1e6) + "M" else if (n >= 1e3) short(n / 1e3) + "k" else n.roundToInt().toString()
    fun percent(n: Double): String = r1(n).let { if (it % 1.0 == 0.0 || it >= 10) "${it.roundToInt()}%" else "$it%" }
    fun span(sec: Double): String { val m = max(ceil(sec / 60).toInt(), 1); return if (m >= 1440) "${m / 1440}d ${m % 1440 / 60}h" else if (m >= 60) "${m / 60}h ${m % 60}m" else "${m}m" }
    /** What a moment adds to a line's value, in the hub's English (drawn through Tr): what the hour (or the day) before it added, and how long its window still had. */
    fun facts(g: UGroup, v: USaid, t: Double): List<String> {
        if (g.tokens) { val n = v.d.roundToInt(); return if (v.ahead || n < 1) emptyList() else listOf(if (n == 1) "1 turn" else "$n turns") }
        val minutes = g.id.toIntOrNull() ?: 0
        return listOfNotNull(if (!v.ahead && abs(v.d) >= .1) "${if (v.d > 0) "+" else "-"}${percent(abs(v.d))} ${if (minutes in 1..1440) "in an hour" else "in a day"}" else null, if (v.reset > t) "resets in ${span(v.reset - t)}" else null)
    }
    /** A line's name, and what tells it from the group's others: the account it is of, and the window when it is not the group's own. */
    fun names(g: UGroup, s: USeries): Pair<String, String> {
        val twin = s.main && g.series.count { it.main && it.provider == s.provider && it.who == s.who && it.name == s.name } > 1
        return s.name to listOf(s.who, if (s.window.isNotEmpty() && !g.tokens && (!s.main || twin)) Tr.t(s.window) else "").filter { it.isNotEmpty() }.joinToString(" · ")
    }
}

/** The line colours, by the hub's slot (assets/web/style.css --series-1..6); one past the last is neutral. */
@Composable
internal fun usageColor(slot: Int): Color {
    val light = dcs.background.luminance() > .5f
    return Color((if (light) listOf(0xFF257DE0, 0xFFE0621A, 0xFF009C80, 0xFFB82390, 0xFF7935C6, 0xFF8D5901) else listOf(0xFF4A9BF5, 0xFFE8743A, 0xFF00A888, 0xFFEA60CF, 0xFF8E5FF2, 0xFF976B15)).getOrNull(slot) ?: return dcs.onSurfaceVariant)
}

/** The page's charts: what the hub last said, and what the person picked. Asked again every minute while the page is up. */
internal class UsageState {
    var chart by mutableStateOf<UChart?>(null)
    var frame by mutableStateOf("24h")
    var group by mutableStateOf("")
    var flipped by mutableStateOf(setOf<String>())
    fun on(s: USeries) = s.main != (s.ids[0] in flipped)
    fun stay() { chart?.frame?.takeIf { it.isNotEmpty() }?.let { frame = it } }
    fun line(id: String): Pair<UGroup, USeries>? = chart?.groups?.firstNotNullOfOrNull { g -> g.series.firstOrNull { id in it.ids }?.let { g to it } }
}
@Composable
internal fun rememberUsage(): UsageState {
    val u = remember { UsageState() }
    LaunchedEffect(DataClient.conn, u.frame) {
        while (DataClient.has("accounts.usage")) {
            // the last charts stay while the hub is away, and so does the range they are of: one that could not be read is not lit over another's lines
            try { Usage.parse(DataClient.call("accounts.usage", JSONObject().put("frame", u.frame)))?.let { u.chart = it } } catch (e: CancellationException) { throw e } catch (_: Exception) {}
            u.stay()
            delay(if (u.chart?.filling == true) 2_000 else 60_000) // a hub that has just started is still reading its history
        }
        u.stay()
    }
    return u
}

/** One line in the scope's box: the wash under each stretch, its curve, what is still ahead of it dashed, and a dot at its end ringed in `ring`. */
private fun DrawScope.usageLine(g: UGroup, s: USeries, color: Color, width: Float, wash: Float, ring: Color?) {
    fun at(t: Double, y: Double) = Offset(size.width * g.across(t), size.height * (1 - (y / g.max).coerceIn(0.0, 1.0)).toFloat())
    for (seg in s.segs) {
        val p = seg.pts; val a = at(p[0].t, p[0].y)
        if (p.size == 1) { drawCircle(color, width, a); continue }
        val line = Path().apply {
            moveTo(a.x, a.y)
            for (i in 1 until p.size) { val q = p[i - 1]; val r = p[i]; val h = (r.t - q.t) / 3; val c1 = at(q.t + h, q.y + q.m * h / 3600); val c2 = at(r.t - h, r.y - r.m * h / 3600); val e = at(r.t, r.y); cubicTo(c1.x, c1.y, c2.x, c2.y, e.x, e.y) }
        }
        if (wash > 0) drawPath(Path().apply { addPath(line); lineTo(at(p.last().t, 0.0).x, size.height); lineTo(a.x, size.height); close() }, Brush.verticalGradient(listOf(color.copy(alpha = color.alpha * wash), color.copy(alpha = 0f)), 0f, size.height))
        drawPath(line, color, style = Stroke(width, cap = StrokeCap.Round, join = StrokeJoin.Round))
    }
    if (s.proj.size > 1) drawPath(Path().apply { s.proj.forEachIndexed { i, (t, y) -> val q = at(t, y); if (i == 0) moveTo(q.x, q.y) else lineTo(q.x, q.y) } }, color.copy(alpha = color.alpha * .75f), style = Stroke(width * .75f, pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx()))))
    val end = s.segs.lastOrNull()?.pts?.last() ?: return
    val q = at(end.t, end.y)
    if (ring != null) { drawCircle(ring, 6.dp.toPx(), q); drawCircle(color, 4.dp.toPx(), q) } else drawCircle(color, 2.5.dp.toPx(), q)
}

/** The line of one window on its account's card: the chart's own line with no axes, 100% its top. */
@Composable
internal fun UsageSpark(g: UGroup, s: USeries) {
    val color = usageColor(s.slot); val foot = dcs.outlineVariant
    Canvas(Modifier.fillMaxWidth().height(28.dp)) {
        drawLine(foot, Offset(0f, size.height), Offset(size.width, size.height), 1.dp.toPx())
        inset(0f, 4.dp.toPx(), 4.dp.toPx(), 1.dp.toPx()) { usageLine(g, s, color, 1.5.dp.toPx(), .28f, null) }
    }
}

/** A row of joined choices: the lit one raised. More than have room (many windows, a large text size) go on in a second row. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun UsageChoices(tag: String, items: List<Pair<String, String>>, lit: String, modifier: Modifier = Modifier, pick: (String) -> Unit) {
    FlowRow(modifier.clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).background(dcs.surface)) {
        items.forEach { (id, label) ->
            val on = id == lit
            Text(label, Modifier.background(if (on) dcs.surfaceContainerHigh else Color.Transparent).clickable { pick(id) }.semantics { selected = on }.testTag("$tag.$id").padding(horizontal = 11.dp, vertical = 8.dp),
                color = if (on) dcs.onSurface else dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1)
        }
    }
}

/** The chart on top of the Accounts page. Nothing until the hub sent one. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun UsageChartCard(u: UsageState) {
    val c = u.chart ?: return
    val g = c.groups.firstOrNull { it.id == u.group } ?: c.groups.firstOrNull() ?: return
    var finger by remember(g.id, c.frame) { mutableStateOf<Float?>(null) }
    val shown = g.series.filter { u.on(it) }
    val whenAt = finger?.takeIf { shown.isNotEmpty() }?.let { Usage.moment(g, g.from + (g.to - g.from) * it, c.now) }
    val said = whenAt?.let { t -> shown.associateWith { Usage.at(it, t, g.near) } } ?: emptyMap()
    Column(Modifier.fillMaxWidth().clip(dShapeCard).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).background(dcs.surfaceVariant).padding(12.dp).testTag("usage.chart"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            UsageChoices("usage.group", c.groups.map { it.id to Tr.t(it.label) }, g.id) { u.group = it }
            UsageChoices("usage.frame", c.frames.map { it to it }, u.frame) { u.frame = it }
        }
        val word = Msg.gpui_acct_now
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DMono(whenAt?.let { Usage.head(c, g, it, word) } ?: Usage.clock(c, c.now), if (whenAt != null) dcs.onSurface else dfaint, 11, modifier = Modifier.testTag("usage.when"))
            if (whenAt != null && whenAt > c.now) DMono(Msg.gpui_usage_at_pace, dcs.onSurfaceVariant, 11)
        }
        UsagePlot(c, g, shown, whenAt, said, word, u.frame != c.frame) { finger = it }
        Column { g.series.forEach { s -> UsageRow(g, s, u.on(s), whenAt, said[s]) { u.flipped = if (s.ids[0] in u.flipped) u.flipped - s.ids[0] else u.flipped + s.ids[0] } } }
        if (c.hint.isNotEmpty()) DText(Tr.t(c.hint), dfaint, 12)
    }
}

@Composable
private fun UsagePlot(c: UChart, g: UGroup, shown: List<USeries>, whenAt: Double?, said: Map<USeries, USaid?>, now: String, waiting: Boolean, finger: (Float?) -> Unit) {
    val measure = rememberTextMeasurer()
    val style = TextStyle(color = dfaint, fontFamily = BpUi, fontSize = 11.sp)
    val ys = remember(g, style) { g.yticks.map { it.first to measure.measure(it.second, style) } }
    val xs = remember(g, style) { g.xticks.map { it.first to measure.measure(it.second, style) } }
    val nowWord = measure.measure(now, style.copy(color = dcs.onSurfaceVariant))
    val colors = shown.map { usageColor(it.slot) }
    val line = dcs.outlineVariant; val rule = if (dcs.background.luminance() > .5f) Color(0xFFBCBAB2) else Color(0xFF353C49); val ring = dcs.surfaceVariant; val ahead = dcs.surfaceContainerHigh; val cross = dcs.onSurfaceVariant
    val words = g.series.joinToString(", ") { s -> Usage.names(g, s).toList().filter { it.isNotEmpty() }.joinToString(" ") + " " + s.text }
    // the axis's words set the plot's place, so a larger text size takes its room from the plot and is never cut
    val gutter = ys.maxOfOrNull { it.second.size.width } ?: 0
    var box by remember { mutableStateOf(0f to 1f) }
    fun share(x: Float) = ((x - box.first) / box.second).coerceIn(0f, 1f)
    Canvas(Modifier.fillMaxWidth().height(216.dp).alpha(if (waiting) .5f else 1f).testTag("usage.plot").semantics { contentDescription = streamed("${Tr.t(g.label)}: $words") }
        .pointerInput(g.id) { detectHorizontalDragGestures(onDragStart = { finger(share(it.x)) }, onDragEnd = { finger(null) }, onDragCancel = { finger(null) }) { e, _ -> e.consume(); finger(share(e.position.x)) } }
        .pointerInput(g.id) { detectTapGestures(onPress = { finger(share(it.x)); tryAwaitRelease(); finger(null) }) }) {
        val left = gutter + 8.dp.toPx(); val top = 7.dp.toPx(); val foot = (nowWord.size.height + 8.dp.toPx()); val w = size.width - left - 6.dp.toPx(); val h = size.height - top - foot
        if (w <= 0 || h <= 0) return@Canvas
        if (box != left to w) box = left to w
        fun y(v: Double) = top + h * (1 - (v / g.max)).toFloat()
        val at = left + w * g.across(c.now)
        drawRect(ahead.copy(alpha = .5f), Offset(at, top), Size(left + w - at, h))
        for ((v, t) in ys) { drawLine(if (v == 0.0) rule else line, Offset(left, y(v)), Offset(left + w, y(v)), 1f); drawText(t, topLeft = Offset(gutter - t.size.width.toFloat(), y(v) - t.size.height / 2f)) }
        drawLine(rule, Offset(at, top), Offset(at, top + h), 1f)
        val wide = (xs.maxOfOrNull { it.second.size.width } ?: 0) + 14.dp.toPx(); val gap = if (xs.size > 1) w * (g.across(xs[1].first) - g.across(xs[0].first)) else w; val every = max(ceil(wide / max(gap, 1f)).toInt(), 1)
        xs.forEachIndexed { i, (t, r) ->
            val x = left + w * g.across(t)
            if ((xs.size - 1 - i) % every == 0 && abs(x - at) > (wide + nowWord.size.width) / 2 && x + r.size.width / 2 <= size.width) drawText(r, topLeft = Offset(max(x - r.size.width / 2f, 0f), top + h + 6.dp.toPx()))
        }
        drawText(nowWord, topLeft = Offset((at - nowWord.size.width / 2f).coerceAtMost(size.width - nowWord.size.width), top + h + 6.dp.toPx()))
        translate(left, top) {
            inset(0f, 0f, size.width - w, size.height - h) {
                // a reset is a dashed line in the account's colour while they are few, a mark on the time axis when they would hatch the chart
                shown.forEachIndexed { i, s ->
                    val many = s.resetsAt.size > 8 || shown.size > 2
                    for (t in s.resetsAt + listOfNotNull(s.reset.toDouble().takeIf { it > 0 && it <= g.to })) { val x = w * g.across(t)
                        if (many) drawLine(colors[i].copy(alpha = .8f), Offset(x, h - 6.dp.toPx()), Offset(x, h), 2.dp.toPx()) else drawLine(colors[i].copy(alpha = .55f), Offset(x, 0f), Offset(x, h), 1.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(2.dp.toPx(), 3.dp.toPx()))) }
                }
                shown.forEachIndexed { i, s -> usageLine(g, s, if (s.main) colors[i] else colors[i].copy(alpha = .7f), (if (s.main) 2.dp else 1.5.dp).toPx(), if (shown.size == 1) .26f else if (shown.size <= 3) .14f else .09f, ring) }
                if (whenAt != null) {
                    val x = w * g.across(whenAt); drawRoundRect(cross, Offset(x - .5.dp.toPx(), 0f), Size(1.dp.toPx(), h), CornerRadius.Zero)
                    shown.forEachIndexed { i, s -> said[s]?.let { val q = Offset(x, h * (1 - (it.y / g.max).coerceIn(0.0, 1.0)).toFloat()); drawCircle(ring, 6.dp.toPx(), q); drawCircle(colors[i], 4.dp.toPx(), q) } }
                }
            }
        }
    }
}

/** A line's row: its key and name, its reading, its pace and reset; while a finger reads the chart, what it said at that moment. A press shows or hides the line. */
@Composable
private fun UsageRow(g: UGroup, s: USeries, on: Boolean, whenAt: Double?, said: USaid?, press: () -> Unit) {
    val (name, more) = Usage.names(g, s); val reading = whenAt != null && on
    // at the largest text the account has a line of its own, and the reset is written out
    val large = LocalDensity.current.fontScale >= 1.5f
    val value = if (!reading) s.text else if (said == null) "–" else if (g.tokens) Usage.human(said.y) else (if (said.ahead) "≈" else "") + Usage.percent(said.y)
    val words = { l: List<String> -> l.filter { it.isNotEmpty() }.joinToString(" · ") { Tr.t(it) } }
    val rest = words(listOf(s.pace, s.resets)); val facts = if (reading) words(said?.let { Usage.facts(g, it, whenAt!!) } ?: emptyList()) else rest
    val tone = if (reading) dcs.onSurface else if (s.tone == "bad") dcs.error else if (s.runsOut || s.tone == "warn") dwarn else dcs.onSurface
    Column(Modifier.fillMaxWidth().clickable(onClick = press).semantics { selected = on }.testTag("usage.line.${s.ids[0]}").padding(vertical = 6.dp).alpha(if (on) 1f else .55f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(Modifier.size(14.dp, if (s.main) 3.dp else 2.dp).background(if (on) usageColor(s.slot) else dcs.outlineVariant))
            if (ProviderMarks.spec(s.provider) != null) ProviderMark(s.provider, 14.dp)
            DText(Tr.t(name), size = 14, lines = 1)
            if (large) Spacer(Modifier.weight(1f)) else Text(streamed(more), Modifier.weight(1f), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            DText(value, tone, 14, bold = true, lines = 1)
        }
        if (large && more.isNotEmpty()) DText(streamed(more), dcs.onSurfaceVariant, 13, Modifier.padding(start = 22.dp), lines = 1)
        // the rows keep their height while the finger moves
        if (facts.isNotEmpty() || rest.isNotEmpty()) Box(Modifier.padding(start = 22.dp)) {
            if (reading) DText(rest.ifEmpty { " " }, Color.Transparent, 12, Modifier.clearAndSetSemantics { }, lines = if (large) 2 else 1)
            DText(facts.ifEmpty { " " }, dcs.onSurfaceVariant, 12, lines = if (large) 2 else 1)
        }
        if (s.note.isNotEmpty()) DText(Tr.t(s.note), if (s.runsOut) dwarn else dfaint, 12, Modifier.padding(start = 22.dp).alpha(if (reading) 0f else 1f))
    }
}
