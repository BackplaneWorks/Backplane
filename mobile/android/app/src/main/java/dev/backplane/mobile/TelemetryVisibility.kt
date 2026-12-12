package dev.backplane.mobile

import android.view.View
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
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

internal class TelemetryText {
    private var lines by mutableStateOf(emptyList<Rect>())
    // A scroll can move a cached layer without drawing its children. Observe the clip
    // relative to the text so scrolling into view invalidates the draw, even at the same size.
    private data class Placement(val coordinates: LayoutCoordinates, val clip: Rect)
    private var placement by mutableStateOf<Placement?>(null)

    fun measured(layout: TextLayoutResult) {
        lines = List(layout.lineCount) { i ->
            Rect(layout.getLineLeft(i), layout.getLineTop(i), layout.getLineRight(i), layout.getLineBottom(i))
        }
    }

    fun placed(c: LayoutCoordinates) {
        val clip = c.boundsInRoot()
        placement = if (clip.isEmpty) null else Placement(c, clip.translate(-c.positionInRoot()))
    }

    fun visible(view: View): Boolean {
        val (c, clip) = placement ?: return false
        if (!c.isAttached || !view.isAttachedToWindow || !view.isShown || view.alpha <= 0f ||
            view.windowVisibility != View.VISIBLE || !view.hasWindowFocus()) return false
        val host = android.graphics.Rect()
        if (!view.getLocalVisibleRect(host)) return false
        val bounds = Rect(host.left.toFloat(), host.top.toFloat(), host.right.toFloat(), host.bottom.toFloat())
        val visible = c.boundsInRoot().intersect(bounds).translate(-c.positionInRoot()).intersect(clip)
        return lines.any { noticeLineVisible(it, visible) }
    }
}

// Recheck after the draw, outside Compose's draw pass. A queued check belongs only
// to this presentation. DataClient still owns once per token per session and retries.
internal class NoticeDraw(private val visible: () -> Boolean, private val shown: () -> Unit) {
    private var pending = false
    private var done = false

    fun drawn(post: (Runnable) -> Boolean) {
        if (done || !visible() || pending) return
        pending = post(Runnable {
            pending = false
            if (!done && visible()) {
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

    val check = remember(text, view, owner, hub, notice) {
        NoticeDraw({
            owner.lifecycle.currentState == Lifecycle.State.RESUMED && text.visible(view) &&
                DataClient.conn == DataClient.Conn.ONLINE && DataClient.usingKey == hub && DataClient.telemetryNotice == notice
        }) { DataClient.telemetryShown(notice.token) }
    }
    DisposableEffect(check) { onDispose { check.dispose() } }
    return positioned.drawWithContent {
        drawContent()
        check.drawn(view::post)
    }
}
