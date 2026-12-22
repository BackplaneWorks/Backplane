package dev.backplane.mobile

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlin.math.max
import kotlin.math.min

/**
 * Pinch, pan and double-tap zoom for one picture fitted in a box (pure, unit-tested). Offsets are in
 * px from the box's centre, scale 1 = fitted. The picture never drifts past its own edges: a side
 * smaller than the box stays centred, a larger one can pan until its edge meets the box's edge.
 */
object PicZoom {
    const val MAX = 6f
    const val DOUBLE_TAP = 2.5f

    data class View(val scale: Float = 1f, val x: Float = 0f, val y: Float = 0f)

    /** The picture's fitted size inside the box (ContentScale.Fit), or the box when the size is unknown. */
    fun fitted(boxW: Float, boxH: Float, picW: Int, picH: Int): Pair<Float, Float> {
        if (picW <= 0 || picH <= 0 || boxW <= 0f || boxH <= 0f) return boxW to boxH
        val f = min(boxW / picW, boxH / picH)
        return picW * f to picH * f
    }

    private fun clampAxis(v: Float, shown: Float, box: Float): Float {
        val room = max(0f, (shown - box) / 2f)
        return v.coerceIn(-room, room)
    }

    fun clamp(v: View, boxW: Float, boxH: Float, fitW: Float, fitH: Float): View =
        v.copy(x = clampAxis(v.x, fitW * v.scale, boxW), y = clampAxis(v.y, fitH * v.scale, boxH))

    /** One gesture step: zoom by [zoom] about the point (cx, cy) in box px, then move by (px, py). */
    fun step(v: View, cx: Float, cy: Float, zoom: Float, px: Float, py: Float, boxW: Float, boxH: Float, fitW: Float, fitH: Float): View {
        val s = (v.scale * zoom).coerceIn(1f, MAX)
        val r = s / v.scale
        // keep the picture's point under the fingers there: from the centre, (c - offset) scales by r
        val ax = cx - boxW / 2f; val ay = cy - boxH / 2f
        val x = ax - (ax - v.x) * r + px
        val y = ay - (ay - v.y) * r + py
        return clamp(View(s, x, y), boxW, boxH, fitW, fitH)
    }

    /** Double tap: zoomed in goes back to fitted; fitted zooms to [DOUBLE_TAP] about the tapped point. */
    fun doubleTap(v: View, cx: Float, cy: Float, boxW: Float, boxH: Float, fitW: Float, fitH: Float): View =
        if (v.scale > 1.01f) View() else step(v, cx, cy, DOUBLE_TAP / v.scale, 0f, 0f, boxW, boxH, fitW, fitH)
}

/**
 * A picture filling its box that pinches to zoom (up to 6x), pans with one or two fingers while zoomed,
 * and double-taps in and out. A single tap calls [onTap] (the full-screen viewer closes on it).
 */
@Composable
internal fun ZoomPic(bytes: ByteArray, modifier: Modifier = Modifier, onTap: (() -> Unit)? = null, zoomKey: Any = bytes) {
    val dims = remember(bytes) {
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, o)
        o.outWidth to o.outHeight
    }
    ZoomBox(zoomKey, dims.first, dims.second, modifier, onTap) { m -> AnimatedPic(bytes, m, contentScale = ContentScale.Fit) }
}

/** [ZoomPic] for a decoded picture (a reply's markdown image). */
@Composable
internal fun ZoomPic(bmp: ImageBitmap, alt: String?, modifier: Modifier = Modifier, onTap: (() -> Unit)? = null) =
    ZoomBox(bmp, bmp.width, bmp.height, modifier, onTap) { m -> Image(bmp, alt, m, contentScale = ContentScale.Fit) }

/** A full-screen black viewer of one zoomable picture; a tap or Back closes it. */
@Composable
internal fun ZoomPicDialog(close: () -> Unit, actions: @Composable () -> Unit = {}, pic: @Composable (Modifier, () -> Unit) -> Unit) =
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            pic(Modifier.fillMaxSize(), close)
            Box(Modifier.align(androidx.compose.ui.Alignment.BottomCenter)) { actions() }
        }
    }

@Composable
private fun ZoomBox(key: Any, picW: Int, picH: Int, modifier: Modifier, onTap: (() -> Unit)?, content: @Composable (Modifier) -> Unit) {
    var box by remember { mutableStateOf(0f to 0f) }
    var view by remember(key) { mutableStateOf(PicZoom.View()) }
    fun fit() = PicZoom.fitted(box.first, box.second, picW, picH)
    Box(
        modifier
            .clipToBounds()
            .onSizeChanged { box = it.width.toFloat() to it.height.toFloat(); val (fw, fh) = fit(); view = PicZoom.clamp(view, box.first, box.second, fw, fh) }
            .pointerInput(key) {
                detectTapGestures(
                    onTap = { onTap?.invoke() },
                    onDoubleTap = { p -> val (fw, fh) = fit(); view = PicZoom.doubleTap(view, p.x, p.y, box.first, box.second, fw, fh) },
                )
            }
            .pointerInput(key) {
                detectTransformGestures { c, pan, zoom, _ ->
                    val (fw, fh) = fit()
                    view = PicZoom.step(view, c.x, c.y, zoom, pan.x, pan.y, box.first, box.second, fw, fh)
                }
            },
    ) {
        content(Modifier.fillMaxSize().graphicsLayer { scaleX = view.scale; scaleY = view.scale; translationX = view.x; translationY = view.y })
    }
}
