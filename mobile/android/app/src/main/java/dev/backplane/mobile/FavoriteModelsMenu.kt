package dev.backplane.mobile

import android.os.Build
import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.StarBorder
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlin.math.hypot

/** One chip's menu while it is up: a finger that is down already drives it ([slide], [letGo]); left open, its rows are buttons. */
internal class FavoriteMenuState(private val thread: String, private val scope: CoroutineScope, private val view: android.view.View) {
    var place by mutableStateOf<FavoritePlace?>(null); private set
    var rows by mutableStateOf<List<FavoriteRow>?>(null); private set
    var hover by mutableStateOf<Int?>(null); private set
    /** dp a second, while a finger is held at the menu's edge. */
    var speed by mutableFloatStateOf(0f); private set
    /** Opened by name (TalkBack): the menu takes the focus. */
    var named by mutableStateOf(false); private set
    var full: () -> Unit = {}; var said: (String) -> Unit = {}
    var chip = Rect.Zero; var density = 1f; var fontScale = 1f
    val scroll = ScrollState(0)
    private var touch: FavoriteTouch? = null; private var x = 0f; private var y = 0f
    private var loading: Job? = null
    /** Why the last listing failed; with none before it there is nothing to show but that. */
    private var lost: String? = null
    val open get() = place != null
    val from get() = FavoriteBox(chip.left / density, chip.top / density, chip.width / density, chip.height / density)
    private val ok get() = rows?.map { it.ok }
    private val offset get() = scroll.value / density

    /** Asked as the finger comes down, so the list is there when the hold is long enough. What was listed last is shown until then. */
    fun load() {
        loading?.cancel(); lost = null
        loading = scope.launch {
            try { DataClient.loadFavorites(thread) } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (e: Exception) {
                lost = e.message ?: ""
                if (open && rows == null) { close(); said(lost!!) }
                return@launch
            }
            heard(DataClient.favoriteRows(thread) ?: return@launch)
        }
    }
    /** Rows on show never change places (a finger may be on its way to one): only their state does; another list shows the next time. */
    private fun heard(now: List<FavoriteRow>) {
        if (!open) return
        val had = rows
        if (had == null) { rows = now; put() } else if (had.map { it.key } == now.map { it.key }) rows = now
    }
    private fun put() {
        val bars = ViewCompat.getRootWindowInsets(view)?.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
        val root = view.rootView; val l = bars?.left ?: 0; val t = bars?.top ?: 0
        val free = FavoriteBox(l / density, t / density, (root.width - l - (bars?.right ?: 0)) / density, (root.height - t - (bars?.bottom ?: 0)) / density)
        val p = FavoritePlace.of(free, from, rows?.size ?: 1, maxOf(44f, 31f * fontScale + 10f))
        place = p
        scope.launch { scroll.scrollTo((p.start * density).toInt()) }
    }
    /** At the finger, in the window; or by name, and then it waits for a tap. */
    fun openAt(px: Float, py: Float) { x = px / density; y = py / density; touch = FavoriteTouch(x, y); haptic(HapticFeedbackConstants.LONG_PRESS); show(false) }
    fun openNamed() { load(); touch = null; show(true) }
    private fun show(byName: Boolean) { named = byName; hover = null; rows = DataClient.favoriteRows(thread); val why = lost; if (rows == null && why != null) { close(); said(why) } else put() }
    fun close() { place = null; touch = null; hover = null; speed = 0f }

    fun slide(px: Float, py: Float) { x = px / density; y = py / density; follow() }
    fun follow() {
        val t = touch ?: return; val p = place ?: return
        val tick = t.move(x, y, p, ok, offset)
        hover = t.hover
        speed = if (t.moved) p.scrolls(x, y, offset) else 0f
        if (tick) haptic(if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.SEGMENT_FREQUENT_TICK else HapticFeedbackConstants.CLOCK_TICK)
    }
    fun letGo() {
        val t = touch ?: return
        when (val e = t.end(ok)) {
            is FavoriteTouch.End.Pick -> press(e.row)
            FavoriteTouch.End.Full -> press(0)
            FavoriteTouch.End.Cancel -> close()
            FavoriteTouch.End.Stay -> { touch = null; hover = null; speed = 0f }
        }
    }
    fun press(i: Int) {
        val all = rows ?: return
        if (all.isEmpty()) { close(); full(); return }
        val r = all.getOrNull(i)?.takeIf { it.ok } ?: return
        close()
        if (r.on) return
        said("")
        scope.launch { try { DataClient.switchModel(thread, r.provider, r.model) } catch (e: Exception) { said(e.message ?: "") } }
    }
    private fun haptic(kind: Int) { if (AppSettings.haptics) view.performHapticFeedback(kind) }
}

@Composable
internal fun rememberFavoriteMenu(thread: String, full: () -> Unit, said: (String) -> Unit): FavoriteMenuState {
    val scope = rememberCoroutineScope(); val view = LocalView.current; val d = LocalDensity.current
    val m = remember(thread, view) { FavoriteMenuState(thread, scope, view) }
    SideEffect { m.full = full; m.said = said; m.density = d.density; m.fontScale = d.fontScale }
    DisposableEffect(m) { onDispose { m.close() } }
    return m
}

/** The long press and the slide, beside the chip's own tap (its `clickable`, after this in the chain): until the hold is long enough nothing is taken from it,
 *  and from then on the whole touch is the menu's, so the tap never comes and nothing else scrolls. */
internal fun Modifier.favoritePress(m: FavoriteMenuState): Modifier = this
    .onGloballyPositioned { val b = it.boundsInWindow(); if (b != m.chip) { if (m.open) m.close(); m.chip = b } } // (the keyboard came or went, the screen was folded)
    .semantics { customActions = listOf(CustomAccessibilityAction(Msg.gpui_picker_favorites) { m.openNamed(); true }) }
    .pointerInput(m) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            m.load()
            val ended = withTimeoutOrNull(350) {
                while (true) {
                    val c = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id }
                    if (c == null || !c.pressed || c.isConsumed || hypot(c.position.x - down.position.x, c.position.y - down.position.y) > viewConfiguration.touchSlop) break
                }
                true
            }
            if (ended != null) return@awaitEachGesture
            m.openAt(m.chip.left + down.position.x, m.chip.top + down.position.y)
            while (true) {
                val c = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id }
                if (c == null || c.isConsumed) { m.close(); break } // the system took the touch
                c.consume()
                m.slide(m.chip.left + c.position.x, m.chip.top + c.position.y)
                if (!c.pressed) { m.letGo(); break }
            }
        }
    }

private object WindowCorner : PopupPositionProvider {
    override fun calculatePosition(anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize) = IntOffset.Zero
}

private fun android.view.View.onScreen(): IntOffset { val at = IntArray(2); getLocationOnScreen(at); return IntOffset(at[0], at[1]) }

/** The menu: a small card of rows at the chip, in a window of its own that leaves the keyboard where it is. */
@Composable
internal fun FavoriteMenu(m: FavoriteMenuState) {
    val p = m.place ?: return
    BackHandler { m.close() }
    val still = motionOff(); val come = remember { Animatable(if (still) 1f else 0f) }
    LaunchedEffect(Unit) { come.animateTo(1f, tween(140)) }
    LaunchedEffect(m.speed != 0f) {
        var last = 0L; var y = m.scroll.value.toFloat()
        while (m.speed != 0f) {
            val now = withFrameNanos { it }
            if (last != 0L) { y = (y + m.speed * m.density * (now - last) / 1e9f).coerceIn(0f, m.scroll.maxValue.toFloat()); m.scroll.scrollTo(y.toInt()); m.follow() }
            last = now
        }
    }
    val owner = LocalView.current
    Popup(WindowCorner, onDismissRequest = { m.close() }, properties = PopupProperties(focusable = m.named, clippingEnabled = false)) {
        // the popup's window does not begin where the app's does (below the status bar, or not): its corner in the app's window; not drawn before it is known
        val own = LocalView.current; var corner by remember { mutableStateOf<IntOffset?>(null) }
        // (a touch beside the card puts a menu left open away; while the finger that opened it is down, its touch never comes here)
        Box(Modifier.fillMaxSize().onGloballyPositioned { corner = own.onScreen() - owner.rootView.onScreen() }.pointerInput(m) { detectTapGestures { m.close() } }) {
            val origin = TransformOrigin(((m.from.x + m.from.w / 2 - p.frame.x) / p.frame.w).coerceIn(0f, 1f), if (p.above) 1f else 0f)
            Column(Modifier.offset { IntOffset(p.frame.x.dp.roundToPx(), p.frame.y.dp.roundToPx()) - (corner ?: IntOffset.Zero) }.size(p.frame.w.dp, p.frame.h.dp)
                .graphicsLayer { alpha = if (corner == null) 0f else come.value; val s = 0.9f + 0.1f * come.value; scaleX = s; scaleY = s; transformOrigin = origin }
                .shadow(8.dp, dShapeCard).clip(dShapeCard).background(dcs.surfaceVariant).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
                .verticalScroll(m.scroll).padding(vertical = FavoritePlace.PAD.dp).semantics { paneTitle = Msg.gpui_picker_favorites }.testTag("favorites")) {
                val rows = m.rows
                if (rows.isNullOrEmpty()) Row(Modifier.fillMaxWidth().height(p.row.dp).background(if (m.hover != null) lit else Color.Transparent).clickable(enabled = rows != null) { m.press(0) }
                    .padding(horizontal = 12.dp).testTag(if (rows == null) "fav.loading" else "fav.none"), verticalAlignment = Alignment.CenterVertically) {
                    if (rows != null) { Icon(Icons.Default.StarBorder, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp)); Spacer(Modifier.width(10.dp)) }
                    Text(if (rows == null) Tr.t("Loading…") else Msg.model_favorites_none, color = if (rows == null) dfaint else dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, lineHeight = 16.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                } else (if (p.above) rows.indices.reversed() else rows.indices).forEach { i -> FavoriteLine(rows[i], p.row, m.hover == i) { m.press(i) } }
            }
        }
    }
}

private val lit @Composable get() = dcs.primary.copy(alpha = 0.18f)

@Composable
private fun FavoriteLine(r: FavoriteRow, height: Float, on: Boolean, press: () -> Unit) {
    Row(Modifier.fillMaxWidth().height(height.dp).background(if (on) lit else Color.Transparent).clickable(enabled = r.ok, role = Role.Button, onClick = press)
        .semantics { selected = r.on }.padding(horizontal = 12.dp).testTag("fav.${r.key}"), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.width(20.dp).alpha(if (r.ok) 1f else .45f), contentAlignment = Alignment.Center) { ProviderMark(r.provider, 18.dp) }
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text(streamed(r.name), color = if (r.ok) dcs.onSurface else dfaint, fontFamily = BpUi, fontSize = 15.sp, fontWeight = if (r.on) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (r.sub.isNotEmpty()) Text(streamed(Tr.t(r.sub)), color = dfaint, fontFamily = BpUi, fontSize = 11.sp, lineHeight = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (r.on) Icon(Icons.Default.Check, null, tint = dcs.primary, modifier = Modifier.padding(start = 4.dp).size(18.dp))
    }
}
