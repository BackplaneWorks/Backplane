package dev.backplane.mobile

import android.view.View
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.text.TextLayoutResult
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState

// The scrolling header can be shorter than the notice. Require a whole line of the
// message inside both the Compose and Android clips. The strip's padding can peek out first.
internal fun noticeLineVisible(line: Rect, clip: Rect) =
    !line.isEmpty && line.left >= clip.left && line.right <= clip.right && line.top >= clip.top && line.bottom <= clip.bottom

// Siblings drawn above the page are invisible to boundsInRoot's ancestor clipping.
// Keep their placements with this DataRoot, independent of the current page or notice.
internal val LocalNoticeOverlays = staticCompositionLocalOf<NoticeOverlays> { error("Missing notice scope") }

internal class NoticeOverlays(
    val pairing: NoticeOverlay = NoticeOverlay { DataClient.askLink != null },
    val downloads: NoticeOverlay = NoticeOverlay { Downloads.rows.isNotEmpty() },
    val linkNote: NoticeOverlay = NoticeOverlay { DataClient.linkNote.isNotEmpty() },
) {
    fun exposes(lines: List<Rect>, clip: Rect, origin: Offset) = lines.any { line ->
        if (!noticeLineVisible(line, clip)) return@any false
        val root = line.translate(origin)
        !pairing.covers(root) && !downloads.covers(root) && !linkNote.covers(root)
    }
}

internal class NoticeOverlay(private val requested: () -> Boolean) {
    private data class Placement(val coordinates: LayoutCoordinates, val bounds: Rect)
    private var placement by mutableStateOf<Placement?>(null)
    private var mounted by mutableStateOf(false)

    fun mount() { mounted = true }
    fun placed(c: LayoutCoordinates) { placement = Placement(c, c.boundsInRoot()) }
    fun dispose() { mounted = false; placement = null }

    fun covers(line: Rect): Boolean {
        // Wait for a newly requested card's first layout. Keep checking a dismissed
        // card until it leaves composition. Sample live bounds again at dispatch.
        val (c, bounds) = placement ?: return mounted || requested()
        fun blocks(rect: Rect) = !rect.isEmpty && rect.overlaps(line)
        return !c.isAttached || blocks(bounds) || blocks(c.boundsInRoot())
    }
}

@Composable
internal fun Modifier.noticeOverlay(overlay: NoticeOverlay): Modifier {
    DisposableEffect(overlay) {
        overlay.mount()
        onDispose { overlay.dispose() }
    }
    return onGloballyPositioned(overlay::placed)
}

internal class TelemetryText {
    private var lines by mutableStateOf(emptyList<Rect>())
    // A scroll can move a cached layer past a card without changing its local clip.
    // Observe both so either change invalidates the draw.
    private data class Placement(val coordinates: LayoutCoordinates, val clip: Rect, val origin: Offset)
    private var placement by mutableStateOf<Placement?>(null)

    fun measured(layout: TextLayoutResult) {
        lines = List(layout.lineCount) { i ->
            Rect(layout.getLineLeft(i), layout.getLineTop(i), layout.getLineRight(i), layout.getLineBottom(i))
        }
    }

    fun placed(c: LayoutCoordinates) {
        val clip = c.boundsInRoot()
        val origin = c.positionInRoot()
        placement = if (clip.isEmpty) null else Placement(c, clip.translate(-origin), origin)
    }

    fun visible(view: View, overlays: NoticeOverlays): Boolean {
        val (c, clip) = placement ?: return false
        if (!c.isAttached || !view.isAttachedToWindow || !view.isShown || view.alpha <= 0f ||
            view.windowVisibility != View.VISIBLE || !view.hasWindowFocus()) return false
        val host = android.graphics.Rect()
        if (!view.getLocalVisibleRect(host)) return false
        val bounds = Rect(host.left.toFloat(), host.top.toFloat(), host.right.toFloat(), host.bottom.toFloat())
        val origin = c.positionInRoot()
        val visible = c.boundsInRoot().intersect(bounds).translate(-origin).intersect(clip)
        return overlays.exposes(lines, visible, origin)
    }
}

// Recheck after the draw, outside Compose's draw pass. A queued check belongs only
// to this presentation. DataClient still owns once per token per session and retries.
internal class NoticeDraw(private val visible: () -> Boolean, private val shown: () -> Unit) {
    private var pending = false
    private var exposed = false
    private var done = false

    fun drawn(post: (Runnable) -> Boolean) {
        if (done) return
        // A covered redraw supersedes an earlier post. Removing the cover alone is not a draw.
        exposed = visible()
        if (!exposed || pending) return
        pending = post(Runnable {
            pending = false
            if (!done && exposed && visible()) {
                done = true
                shown()
            }
        })
    }

    fun dispose() { done = true }
}

@Composable
internal fun Modifier.observeNotice(text: TelemetryText, hub: String, notice: DTelemetryNotice): Modifier {
    val view = LocalView.current
    val owner = LocalLifecycleOwner.current
    val state by owner.lifecycle.currentStateAsState()
    val positioned = onGloballyPositioned(text::placed)
    if (state != Lifecycle.State.RESUMED || !LocalWindowInfo.current.isWindowFocused || DataClient.conn != DataClient.Conn.ONLINE) return positioned

    val overlays = LocalNoticeOverlays.current
    val revision = DataClient.noticeRevision
    val check = remember(text, view, owner, hub, notice, revision, overlays) {
        NoticeDraw({
            owner.lifecycle.currentState == Lifecycle.State.RESUMED && text.visible(view, overlays) &&
                DataClient.conn == DataClient.Conn.ONLINE && DataClient.usingKey == hub &&
                DataClient.noticeRevision == revision && DataClient.telemetryNotice == notice
        }) { DataClient.telemetryShown(notice.token) }
    }
    DisposableEffect(check) { onDispose { check.dispose() } }
    return positioned.drawWithContent {
        drawContent()
        check.drawn(view::post)
    }
}
