package dev.backplane.mobile

import android.graphics.Bitmap
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.text.Layout
import android.text.StaticLayout
import android.text.TextPaint
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.CallMade
import androidx.compose.material.icons.automirrored.filled.Undo
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.*
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import kotlin.coroutines.resume
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

// The viewer's modes on Android: the bar of buttons, the finger that draws and holds marks, and the marks over the plot or the model.
// The rules are DesignMarks.kt's, the same as the iPhone's.

/** The marks of one file while they are made. Kept for the app's life, so another tab or the thread and back loses none. */
internal class MarkDraft {
    var book by mutableStateOf(MarkBook())
    var note by mutableStateOf("")
    /** The mark whose words are being typed; -1: none. */
    var writing by mutableIntStateOf(-1)
    private var typed = false
    fun written() { if (writing >= 0) book = book.dropEmpty(writing); writing = -1; typed = false }
    fun write(text: String) {
        val m = book.marks.getOrNull(writing) ?: return
        book = book.write(writing, MarkPaint.fitted(m.copy(label = MarkupWords.clipped(text, if (m.tool == MarkTool.TEXT) 2000 else 200))), !typed); typed = true
    }
    fun letters(k: Float) {
        val m = book.marks.getOrNull(book.selected) ?: return
        val (a, b) = m.points
        book = book.set(book.selected, MarkPaint.fitted(m.copy(letter = m.letter * k, points = listOf(a, Pt(a.x + (b.x - a.x) * k, b.y)))))
    }
    companion object { val all = mutableStateMapOf<String, MarkDraft>() }
}

internal object MarkPaint {
    private const val PAD = 0.4f // of a letter's height
    private fun words(text: String, size: Float, width: Float): StaticLayout {
        val p = TextPaint(Paint.ANTI_ALIAS_FLAG).apply { textSize = size; color = 0xffffffff.toInt(); typeface = android.graphics.Typeface.create(android.graphics.Typeface.DEFAULT, android.graphics.Typeface.BOLD) }
        return StaticLayout.Builder.obtain(text, 0, text.length, p, max(1, width.toInt())).setAlignment(Layout.Alignment.ALIGN_NORMAL).setIncludePad(false).build()
    }
    /** The box as high as its words need at its width. Measured at one size, whatever the zoom. */
    fun fitted(m: DesignMark): DesignMark {
        if (m.tool != MarkTool.TEXT || m.letter <= 0f || m.points.size != 2) return m
        val em = 100f; val k = em / m.letter; val (a, b) = m.points
        val h = words(m.label.ifEmpty { " " }, em, abs(b.x - a.x) * k - 2 * PAD * em).height
        return m.copy(points = listOf(a, Pt(b.x, a.y + (h + 2 * PAD * em) / k)))
    }
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE; strokeCap = Paint.Cap.ROUND; strokeJoin = Paint.Join.ROUND }
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG)

    /** `d`: pixels a dp. `accent` 0: no handles (the picture that is sent). */
    fun marks(c: android.graphics.Canvas, marks: List<DesignMark>, selected: Int, d: Float, accent: Int, lens: (DesignMark) -> MarkView?) {
        var n = 0
        marks.forEachIndexed { i, raw ->
            val v = lens(raw) ?: return@forEachIndexed
            val m = if (raw.tool == MarkTool.ZONE) raw.completed() ?: raw else raw
            if (m.tool == MarkTool.PIN) n++
            one(c, m, v, n, d)
            if (accent != 0 && i == selected) {
                val r = MarkTouch.rect(m, v)
                line.color = accent; line.strokeWidth = 1.5f * d
                if (m.tool != MarkTool.ARROW) {
                    val by = if (m.tool == MarkTool.PIN) 16f else 5f
                    line.pathEffect = DashPathEffect(floatArrayOf(5 * d, 4 * d), 0f)
                    c.drawRect((r.l - by) * d, (r.t - by) * d, (r.r + by) * d, (r.b + by) * d, line); line.pathEffect = null
                }
                for (h in MarkTouch.handles(m, v)) { fill.color = accent; c.drawCircle(h.x * d, h.y * d, 10.5f * d, fill); fill.color = -1; c.drawCircle(h.x * d, h.y * d, 7.5f * d, fill) }
            }
        }
    }
    private fun one(c: android.graphics.Canvas, m: DesignMark, v: MarkView, n: Int, d: Float) {
        val s = m.points.map { v.screen(it).let { p -> Pt(p.x * d, p.y * d) } }
        val a = s.first(); val b = s.last(); val color = 0xff000000.toInt() or m.color
        val path = Path().apply { moveTo(a.x, a.y) }
        when (m.tool) {
            MarkTool.PIN -> {
                fill.color = color; c.drawCircle(a.x, a.y, 12 * d, fill)
                val p = TextPaint(Paint.ANTI_ALIAS_FLAG).apply { this.color = -1; textSize = 13 * d; textAlign = Paint.Align.CENTER; isFakeBoldText = true }
                c.drawText(n.toString(), a.x, a.y + 4.7f * d, p); return
            }
            MarkTool.TEXT -> {
                val size = m.letter * v.scale * 1000 * d; val r = MarkTouch.rect(m, v); val box = RectF(r.l * d, r.t * d, r.r * d, r.b * d); val round = min(6 * d, size * 0.3f)
                fill.color = 0xe6101722.toInt(); c.drawRoundRect(box, round, round, fill)
                line.color = color; line.strokeWidth = 1.5f * d; c.drawRoundRect(box, round, round, line)
                if (size < 4 || size > 4000) return
                // the words are laid out at the size they were measured at, then drawn to scale: a line never breaks elsewhere at another zoom
                val em = 100f; val k = size / em
                c.save(); c.translate(box.left + PAD * size, box.top + PAD * size); c.scale(k, k); words(m.label, em, box.width() / k - 2 * PAD * em).draw(c); c.restore(); return
            }
            MarkTool.ARROW -> {
                path.lineTo(b.x, b.y); val t = atan2(b.y - a.y, b.x - a.x)
                for (q in floatArrayOf(-0.48f, 0.48f)) { path.moveTo(b.x, b.y); path.lineTo(b.x - 14 * d * cos(t + q), b.y - 14 * d * sin(t + q)) }
            }
            MarkTool.BOX -> { path.lineTo(b.x, a.y); path.lineTo(b.x, b.y); path.lineTo(a.x, b.y); path.close() }
            else -> { if (s.size == 1) path.lineTo(a.x + 0.1f, a.y); s.drop(1).forEach { path.lineTo(it.x, it.y) }; if (m.tool == MarkTool.ZONE) { path.close(); fill.color = (color and 0xffffff) or 0x30000000; c.drawPath(path, fill) } }
        }
        line.color = 0xbfffffff.toInt(); line.strokeWidth = 5 * d; c.drawPath(path, line)
        line.color = color; line.strokeWidth = 2.8f * d; c.drawPath(path, line)
    }
}

/** One finger on the view, while it does not move the camera: it draws, holds a mark, or draws the box of a selection. */
internal class MarkHand {
    /** The page shows a card at its lower end: Undo and Send come back when it is closed. */
    var covered by mutableStateOf(false)
    var mode by mutableStateOf(ViewerMode.MOVE)
    var draft by mutableStateOf<MarkDraft?>(null)
    /** One finger draws a selection's box in Select (the hub can say what is in it). */
    var boxes = false
    var onBox: (MarkRect) -> Unit = {}
    var surface: PlotSurface? = null
    /** Goes up with every change of the camera: what is drawn over it is drawn again. */
    var camera by mutableIntStateOf(0)
    var stroke by mutableStateOf<DesignMark?>(null); private set
    var marquee by mutableStateOf<MarkRect?>(null)
    var held by mutableStateOf<Pair<MarkGrip, DesignMark>?>(null); private set
    private var start = Pt(0f, 0f)
    private var moving = false
    private var ghost = false // the finger only ends the typing

    fun lens(m: DesignMark) = surface?.lens(m.anchor)
    private fun grip(p: Pt, only: Boolean = false) = draft?.book?.let { MarkTouch.grip(p, it.marks, it.selected, only, ::lens) }

    /** A finger came down. True: it is not the camera's. */
    fun down(p: Pt): Boolean {
        start = p; moving = false; ghost = (draft?.writing ?: -1) >= 0
        return ghost || mode.tool != null || (mode == ViewerMode.SELECT && boxes) || grip(p, only = true) != null
    }
    fun move(ps: List<Pt>) {
        val p = ps.lastOrNull() ?: return
        if (ghost) return
        if (!moving) {
            if (hypot(p.x - start.x, p.y - start.y) < MarkTouch.SLOP) return
            moving = true
            val g = grip(start, only = true); val d = draft; val t = mode.tool; val s = surface
            if (g != null && d != null) held = g to d.book.marks[g.mark]
            else if (t != null && d != null && s != null && !d.book.full) {
                val at = s.place(start)
                s.lens(at)?.let { v -> d.book = d.book.select(-1); stroke = DesignMark(t, listOf(v.mm(start)), anchor = at) }
            }
        }
        val h = held; val d = draft; val k = stroke
        if (h != null && d != null) {
            lens(h.second)?.let { v -> d.book = d.book.drag(h.first.mark, MarkPaint.fitted(MarkTouch.dragged(h.second, h.first, p.x - start.x, p.y - start.y, v))) }
        } else if (k != null) {
            val v = lens(k) ?: return
            stroke = when (k.tool) {
                MarkTool.PIN -> k.copy(points = listOf(v.mm(p)))
                MarkTool.ARROW, MarkTool.BOX, MarkTool.TEXT -> k.copy(points = listOf(k.points[0], v.mm(p)))
                else -> {
                    val least = if (k.tool == MarkTool.ZONE) 4f else 1.5f; val out = k.points.toMutableList()
                    for (q in ps) { val l = v.screen(out.last()); if (hypot(q.x - l.x, q.y - l.y) >= least && out.size < 1024) out += v.mm(q) }
                    k.copy(points = out)
                }
            }
        } else if (mode == ViewerMode.SELECT && boxes) marquee = MarkRect(min(start.x, p.x), min(start.y, p.y), max(start.x, p.x), max(start.y, p.y))
    }
    fun up(p: Pt) {
        if (ghost) { draft?.written(); return }
        if (!moving) { tap(p); return }
        val h = held; val d = draft; val k = stroke
        if (h != null && d != null) {
            val now = d.book.marks[h.first.mark]
            d.book = d.book.drag(h.first.mark, h.second).set(h.first.mark, surface?.settled(now) ?: now)
        } else if (k != null && d != null) {
            val v = lens(k)
            if (v != null) {
                var m = k
                if (k.tool == MarkTool.TEXT) {
                    val r = MarkTouch.rect(k, v)
                    m = MarkPaint.fitted(k.copy(points = listOf(v.mm(Pt(r.l, r.t)), v.mm(Pt(r.l + max(r.w, 96f), r.t + 30))), letter = MarkTouch.LETTERS / (v.scale * 1000)))
                }
                m.completed()?.let { add(surface?.settled(it) ?: it) }
            }
        } else marquee?.let { if (it.w > 12 || it.h > 12) onBox(it) else marquee = null }
        held = null; stroke = null
    }
    /** A second finger came down, or the system took the touch: as if the finger had never moved. */
    fun cancel() { val h = held; val d = draft; if (h != null && d != null) d.book = d.book.drag(h.first.mark, h.second); held = null; stroke = null; if (moving) marquee = null }

    /** A tap while the finger moves the view or selects. True: it was the marks'. */
    fun tapped(p: Pt): Boolean {
        val d = draft ?: return false
        grip(p)?.let { take(it.mark); return true }
        if (d.book.selected < 0) return false
        d.book = d.book.select(-1); return true
    }
    private fun take(i: Int) { val d = draft ?: return; if (d.book.selected == i && d.book.marks[i].tool == MarkTool.TEXT) edit() else d.book = d.book.select(i) }
    private fun tap(p: Pt) {
        val t = mode.tool
        if (t == null) { if (!tapped(p)) surface?.let { it.pick(p.x * it.dp, p.y * it.dp) }; return }
        val d = draft ?: return; val s = surface ?: return
        grip(p)?.let { take(it.mark); return }
        // with a mark in hand a tap beside it only lets go: no mark nobody meant
        if (d.book.selected >= 0) { d.book = d.book.select(-1); return }
        if (d.book.full) return
        val at = s.place(p); val v = s.lens(at) ?: return
        add(s.settled(MarkPaint.fitted(MarkTouch.placed(t, p, v).copy(anchor = at))))
    }
    private fun add(m: DesignMark) { val d = draft ?: return; d.book = d.book.add(m); if (m.tool == MarkTool.TEXT && d.book.selected >= 0) edit() }
    fun edit() {
        val d = draft ?: return; val m = d.book.marks.getOrNull(d.book.selected) ?: return
        d.writing = d.book.selected
        lens(m)?.let { surface?.reveal(MarkTouch.rect(m, it)) }
    }
    /** The view got another size: what is being written stays in sight. */
    fun resized() { val d = draft ?: return; if (d.writing >= 0) d.book.marks.getOrNull(d.writing)?.let { m -> lens(m)?.let { surface?.reveal(MarkTouch.rect(m, it)) } } }
    fun pick(m: ViewerMode) { draft?.written(); draft?.let { it.book = it.book.select(-1) }; marquee = null; mode = if (mode == m) ViewerMode.MOVE else m }
}

internal fun ViewerMode.icon(): ImageVector = when (tool) {
    null -> if (this == ViewerMode.MOVE) Icons.Filled.PanTool else Icons.Filled.HighlightAlt
    MarkTool.TEXT -> Icons.Filled.TextFields
    MarkTool.BOX -> Icons.Filled.CropSquare
    MarkTool.ARROW -> Icons.AutoMirrored.Filled.CallMade
    MarkTool.PEN -> Icons.Filled.Draw
    MarkTool.PIN -> Icons.Outlined.PushPin
    MarkTool.ZONE -> Icons.Filled.Pentagon
}
internal fun ViewerMode.title(): String = when (tool) {
    null -> if (this == ViewerMode.MOVE) Msg.gpui_redline_move else Msg.viewer_mode_select
    MarkTool.TEXT -> Msg.viewer_mode_text
    MarkTool.BOX -> Msg.ios_pad_box
    MarkTool.ARROW -> Msg.gpui_redline_arrow
    MarkTool.PEN -> Msg.ios_pad_pen
    MarkTool.PIN -> Msg.menu_pin
    MarkTool.ZONE -> Msg.gpui_redline_keepout
}
internal fun ViewerMode.hint(model: Boolean, boxes: Boolean): String = when (tool) {
    null -> if (this == ViewerMode.MOVE) (if (model) Msg.viewer_mode_turn_hint else Msg.viewer_mode_move_hint) else if (boxes) Msg.viewer_mode_select_hint else Msg.viewer_mode_tap_hint
    MarkTool.TEXT -> Msg.viewer_mode_text_hint
    MarkTool.BOX -> Msg.viewer_mode_box_hint
    MarkTool.ARROW -> Msg.viewer_mode_arrow_hint
    MarkTool.PEN -> Msg.ios_pad_hint_pen
    MarkTool.PIN -> Msg.viewer_mode_pin_hint
    MarkTool.ZONE -> Msg.viewer_mode_zone_hint
}

/** A design page with its modes: the bar under it, or at its right where the phone lies on its side, and the marks over it. */
@Composable
internal fun ViewerFrame(hand: MarkHand, modes: List<ViewerMode>, model: Boolean, send: suspend (MarkDraft) -> Unit, modifier: Modifier = Modifier, content: @Composable BoxScope.() -> Unit) {
    val side = LocalConfiguration.current.let { it.screenHeightDp < 480 && it.screenWidthDp > it.screenHeightDp }
    val shown = modes.size > 1 && (hand.draft?.writing ?: -1) < 0 // (the keyboard needs the room)
    var hint by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    LaunchedEffect(hint) { if (hint.isNotEmpty()) { delay(3500); hint = "" } }
    LaunchedEffect(hand.draft?.writing) { if ((hand.draft?.writing ?: -1) < 0) hand.surface?.unreveal() }
    val pick = { m: ViewerMode -> hand.pick(m); hint = hand.mode.hint(model, hand.boxes) }
    Box(modifier.fillMaxSize()) {
        Box(Modifier.fillMaxSize().padding(bottom = if (shown && !side) 56.dp else 0.dp, end = if (shown && side) 128.dp else 0.dp).clipToBounds()) {
            content()
            val lift = if (model) 64f else 10f
            MarkLayer(hand, lift)
            if (!hand.covered || (hand.draft?.writing ?: -1) >= 0) MarkFoot(hand, if ((hand.draft?.book?.selected ?: -1) < 0) hint else "", lift.dp, side) { sending = true }
        }
        if (shown) ModeBar(hand.mode, modes, side, Modifier.align(if (side) Alignment.CenterEnd else Alignment.BottomCenter), pick)
    }
    val d = hand.draft
    if (sending && d != null) MarkSendSheet(d, { sending = false }, send) { hand.pick(ViewerMode.MOVE) }
}

@Composable
private fun ModeBar(mode: ViewerMode, modes: List<ViewerMode>, side: Boolean, modifier: Modifier, pick: (ViewerMode) -> Unit) {
    var more by remember { mutableStateOf(false) }
    val one: @Composable (ViewerMode?, Modifier) -> Unit = { it, m ->
        if (it != null) ModeButton(it.icon(), it.title(), mode == it, "viewer.mode." + it.id, m) { pick(it) }
        else Box(m) {
            val other = mode in ViewerMode.more
            ModeButton(if (other) mode.icon() else Icons.Filled.Draw, if (other) mode.title() else Msg.viewer_mode_more, other, "viewer.mode.more", Modifier.fillMaxSize()) { more = true }
            DropdownMenu(more, { more = false }) {
                ViewerMode.more.forEach { t -> DropdownMenuItem(text = { DText(t.title(), dcs.onSurface, 14) }, leadingIcon = { Icon(t.icon(), null, tint = if (mode == t) dcs.primary else dcs.onSurface) }, onClick = { more = false; pick(t) }, modifier = Modifier.testTag("viewer.mode." + t.id)) }
            }
        }
    }
    // (two columns: a phone on its side has no height for six buttons, and plenty of width)
    val all = if (modes.any { it.tool != null }) modes + null else modes
    if (side) Column(modifier.fillMaxHeight().width(128.dp).background(dcs.surfaceVariant).testTag("viewer.modes")) {
        all.chunked(2).forEach { two -> Row(Modifier.fillMaxWidth().weight(1f)) { two.forEach { one(it, Modifier.weight(1f).fillMaxHeight()) } } }
    } else Row(modifier.fillMaxWidth().height(56.dp).background(dcs.surfaceVariant).testTag("viewer.modes")) { all.forEach { one(it, Modifier.weight(1f).fillMaxHeight()) } }
}

@Composable
private fun ModeButton(icon: ImageVector, label: String, on: Boolean, tag: String, modifier: Modifier, press: () -> Unit) {
    Column(modifier.padding(horizontal = 3.dp, vertical = 4.dp).clip(dShape).background(if (on) dcs.primary else Color.Transparent).clickable(role = Role.Tab, onClick = press)
        .semantics(mergeDescendants = true) { selected = on; contentDescription = label }.testTag(tag), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
        Icon(icon, null, tint = if (on) dcs.onPrimary else dcs.onSurface, modifier = Modifier.size(21.dp))
        DText(label, if (on) dcs.onPrimary else dcs.onSurfaceVariant, 10, lines = 1)
    }
}

/** The marks, the handles of the one in hand, and the small bar over it. */
@Composable
private fun BoxScope.MarkLayer(hand: MarkHand, lift: Float) {
    val d = hand.draft; val accent = dcs.primary.toArgb(); val s = hand.surface ?: return
    Canvas(Modifier.matchParentSize().testTag("viewer.marks")) {
        hand.camera // drawn again with every change of it
        val b = d?.book
        drawIntoCanvas { c ->
            if (b != null) MarkPaint.marks(c.nativeCanvas, b.marks + listOfNotNull(hand.stroke), if (d.writing >= 0) -1 else b.selected, density, accent, hand::lens)
            hand.marquee?.let { r ->
                val p = Paint(Paint.ANTI_ALIAS_FLAG); p.color = (accent and 0xffffff) or 0x22000000
                c.nativeCanvas.drawRect(r.l * density, r.t * density, r.r * density, r.b * density, p)
                p.style = Paint.Style.STROKE; p.strokeWidth = 1.5f * density; p.color = accent
                c.nativeCanvas.drawRect(r.l * density, r.t * density, r.r * density, r.b * density, p)
            }
        }
    }
    val b = d?.book ?: return
    val m = b.marks.getOrNull(b.selected) ?: return
    if (d.writing >= 0 || hand.held != null || hand.stroke != null) return
    hand.camera
    val v = hand.lens(m) ?: return
    val r = MarkTouch.rect(m, v); val n = if (m.tool == MarkTool.TEXT) 4 else 1; val w = n * 48f; val h = 48f
    val y = MarkTouch.barY(r, h, 8f, v.h - lift - 52) // (under it: Undo and Send)
    val x = ((r.l + r.r) / 2 - w / 2).coerceIn(6f, max(6f, v.w - w - 6))
    Row(Modifier.offset { IntOffset((x * s.dp).toInt(), (y * s.dp).toInt()) }.clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)) {
        if (m.tool == MarkTool.TEXT) {
            MarkButton(Icons.Filled.Edit, Msg.viewer_mark_edit, "design.mark.edit") { hand.edit() }
            MarkButton(Icons.Filled.TextDecrease, Msg.viewer_mark_smaller, "design.mark.smaller") { d.letters(1 / 1.2f) }
            MarkButton(Icons.Filled.TextIncrease, Msg.viewer_mark_larger, "design.mark.larger") { d.letters(1.2f) }
        }
        MarkButton(Icons.Filled.Delete, Msg.common_delete, "design.mark.delete", dcs.error) { d.book = d.book.remove(d.book.selected) }
    }
}
@Composable
private fun MarkButton(icon: ImageVector, label: String, tag: String, tint: Color = dcs.onSurface, press: () -> Unit) =
    Box(Modifier.size(48.dp).clickable(onClick = press).semantics { contentDescription = label }.testTag(tag), contentAlignment = Alignment.Center) { Icon(icon, null, tint = tint, modifier = Modifier.size(21.dp)) }

/** Over the page's lower end: the words being typed; else what the mode does, and the marks' Undo and Send. */
@Composable
private fun BoxScope.MarkFoot(hand: MarkHand, hint: String, lift: androidx.compose.ui.unit.Dp, side: Boolean, send: () -> Unit) {
    val d = hand.draft
    if (d != null && d.writing >= 0) {
        val focus = remember { FocusRequester() }
        if (!side) LaunchedEffect(d.writing) { focus.requestFocus() }
        androidx.activity.compose.BackHandler { d.written() }
        val words: @Composable (Modifier, Int) -> Unit = { m, lines ->
            Row(m.fillMaxWidth().background(dcs.surfaceVariant).padding(10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.Bottom) {
                DField(d.book.marks.getOrNull(d.writing)?.label.orEmpty(), { d.write(it) }, Msg.viewer_mark_words, Modifier.weight(1f).testTag("design.mark.words"), lines = lines, focus = focus, atEnd = true)
                DBtn(Msg.tour_done, true, modifier = Modifier.testTag("design.mark.done")) { d.written() }
            }
        }
        // on its side the keyboard leaves nothing of this page: the words go over the page's top then
        if (side) Dialog({ d.written() }, DialogProperties(usePlatformDefaultWidth = false)) {
            LaunchedEffect(Unit) { focus.requestFocus() }
            Box(Modifier.fillMaxSize().clickable(remember { androidx.compose.foundation.interaction.MutableInteractionSource() }, null) { d.written() }) { words(Modifier.align(Alignment.TopCenter), 3) }
        } else words(Modifier.align(Alignment.BottomCenter), 4)
        return
    }
    val marked = d?.book?.marks?.isNotEmpty() == true; val undo = d?.book?.canUndo == true
    Column(Modifier.align(if (side) Alignment.BottomStart else Alignment.BottomCenter).padding(bottom = lift, start = 12.dp, end = 12.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (hint.isNotEmpty()) DText(hint, dcs.onSurface, 13, Modifier.clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).padding(horizontal = 12.dp, vertical = 8.dp).testTag("viewer.mode.hint"), lines = 2)
        if (marked || undo) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DBtn(Msg.ios_pad_undo, false, enabled = undo, modifier = Modifier.testTag("design.undo")) { d?.let { it.book = it.book.undo() } }
            if (marked) DBtn(Msg.gpui_redline_send, true, modifier = Modifier.testTag("design.review"), onClick = send)
        }
    }
}

/** What goes to the thread: a note, each mark with its words, and Send. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MarkSendSheet(d: MarkDraft, close: () -> Unit, send: suspend (MarkDraft) -> Unit, sent: () -> Unit) {
    val scope = rememberCoroutineScope(); var busy by remember { mutableStateOf(false) }; var failure by remember { mutableStateOf("") }
    ModalBottomSheet(onDismissRequest = { if (!busy) close() }, shape = dShapeSheet, containerColor = dcs.surfaceVariant, dragHandle = null, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(14.dp).imePadding(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            DField(d.note, { d.note = MarkupWords.clipped(it, 16384) }, Msg.review_note, Modifier.testTag("design.note"), lines = 6)
            if (failure.isNotEmpty()) DText(failure, dcs.error, 13, lines = 4)
            DBtn(Msg.gpui_redline_send, true, busy = busy, modifier = Modifier.fillMaxWidth().testTag("design.send")) {
                busy = true; failure = ""
                scope.launch { runCatching { send(d) }.onSuccess { d.book = MarkBook(); d.note = ""; close(); sent() }.onFailure { failure = it.message ?: Msg.gpui_redline_error }; busy = false }
            }
            d.book.marks.forEachIndexed { i, m ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Icon(ViewerMode.of(m.tool).icon(), ViewerMode.of(m.tool).title(), tint = dcs.onSurfaceVariant, modifier = Modifier.size(22.dp))
                    DField(m.label, { t -> d.writing = i; d.write(t); d.writing = -1 }, Msg.gpui_redline_label, Modifier.weight(1f).testTag("design.label.$i"), lines = 4)
                }
            }
            DBtn(Msg.viewer_mark_clear, false, enabled = !busy, danger = true, modifier = Modifier.fillMaxWidth().testTag("design.clear")) { d.book = d.book.clear(); close() }
        }
    }
}

/** The view with its marks, as a PNG: what goes with a message where the hub draws no markup. */
internal suspend fun markedPicture(hand: MarkHand): ByteArray? {
    val s = hand.surface ?: return null
    if (s.width <= 0 || s.height <= 0) return null
    val bmp = Bitmap.createBitmap(s.width, s.height, Bitmap.Config.ARGB_8888)
    val ok = kotlinx.coroutines.suspendCancellableCoroutine { go -> android.view.PixelCopy.request(s, bmp, { if (go.isActive) go.resume(it == android.view.PixelCopy.SUCCESS) }, android.os.Handler(android.os.Looper.getMainLooper())) }
    if (!ok) return null
    MarkPaint.marks(android.graphics.Canvas(bmp), hand.draft?.book?.marks.orEmpty(), -1, s.dp, 0, hand::lens)
    return ByteArrayOutputStream().also { bmp.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
}

/** A plot's marks: the hub draws them on the design itself and names what they touch. */
internal suspend fun sendMarks(hand: MarkHand, d: MarkDraft, key: String, thread: String, layers: DataClient.Layers?, light: Boolean) {
    val v = hand.surface?.lens(null) ?: return
    val (marks, note) = if (DataClient.has("textMarks")) d.book.marks to d.note else MarkupWords.plain(d.book.marks, d.note)
    val c = v.mm(Pt(v.w / 2, v.h / 2))
    DataClient.call("viewer.redline", JSONObject().put("thread", thread).put("key", key).put("note", note)
        .put("center", JSONArray(listOf(c.x.toDouble(), c.y.toDouble()))).put("scale", (v.scale * 1000).toDouble()).put("size", JSONArray(listOf(v.w.toDouble(), v.h.toDouble())))
        .put("labels", JSONArray(marks.map { it.label })).put("marks", JSONArray(marks.map { it.json() }))
        .put("off", layers?.off ?: 0).put("dim", layers?.dim ?: 0).put("lift", layers?.lift ?: 255).put("light", light))
}
internal suspend fun sendMarkedPicture(hand: MarkHand, d: MarkDraft, thread: String, view: String, file: String) {
    check(DataClient.conn == DataClient.Conn.ONLINE) { Tr.t("Not connected to the hub.") }
    val png = markedPicture(hand)
    check(png != null && DataClient.canSendImages) { Msg.gpui_redline_error }
    DataClient.send(thread, listOf(d.note.trim(), MarkupWords.block(d.book.marks, view, file)).filter { it.isNotEmpty() }.joinToString("\n\n"), listOf(png))
}
