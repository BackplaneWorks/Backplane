package dev.backplane.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs

// The shared pieces of the redesigned screens: the same rules as the iPhone's DesignKit, on Android's controls.
//
//   One filled button per screen. Everything else is quiet, or in a menu, a swipe or a long press.
//   Depth comes from the ground and the cards on it, not from outlines. No box inside a box.
//   Status is a symbol and a word; colour only repeats it. Plain sentence case, no small capitals.
//   Mono is for code, paths and ids.
//
// A page is `KitPage { LazyColumn { kitFeed { head(…); group { row(…) { … } } } } }`.

object Kit {
    /** The desktop's colours by the desktop's names. */
    private val t: BpTokens @Composable @ReadOnlyComposable get() = if (MaterialTheme.colorScheme.background.luminance() > .5f) bpLight else bpDark
    val light: Boolean @Composable @ReadOnlyComposable get() = t === bpLight
    val text: Color @Composable @ReadOnlyComposable get() = t.text
    val dim: Color @Composable @ReadOnlyComposable get() = t.dim
    /** Marks and rules only; words are [dim] or stronger, so they can be read. */
    val faint: Color @Composable @ReadOnlyComposable get() = t.faint
    val line: Color @Composable @ReadOnlyComposable get() = t.line
    val accent: Color @Composable @ReadOnlyComposable get() = t.accent
    val onAccent: Color @Composable @ReadOnlyComposable get() = t.onAccent
    val ok: Color @Composable @ReadOnlyComposable get() = t.ok
    val warn: Color @Composable @ReadOnlyComposable get() = t.warn
    val bad: Color @Composable @ReadOnlyComposable get() = t.bad
    /** Behind everything; the cards on it are the lighter of the two in both looks. */
    val ground: Color @Composable @ReadOnlyComposable get() = t.let { if (it === bpLight) it.panel else it.bg }
    val card: Color @Composable @ReadOnlyComposable get() = t.let { if (it === bpLight) it.bg else it.panel }
    /** Pressed, chosen, or a field inside a card. */
    val well: Color @Composable @ReadOnlyComposable get() = t.raise
    /** Stands on a well: the chosen part of a switch. */
    val raised: Color @Composable @ReadOnlyComposable get() = t.let { if (it === bpLight) it.bg else it.line }

    // spacing (a 4 dp step), corners and the least side of anything that is pressed
    val tight = 4.dp; val small = 8.dp; val medium = 12.dp; val gutter = 16.dp; val large = 24.dp
    val inner = RoundedCornerShape(10.dp); val cardCorner = 18.dp; val cardShape = RoundedCornerShape(cardCorner)
    val touch = 48.dp
    /** Between the screen's edge and the cards. */
    val side = 12.dp
}

/** A page of cards on the ground. What was written for bars and panels (`background`, `surfaceVariant`) draws on the ground and as a card inside it. */
@Composable
fun KitPage(content: @Composable () -> Unit) = MaterialTheme(
    colorScheme = MaterialTheme.colorScheme.copy(background = Kit.ground, surface = Kit.ground, surfaceVariant = Kit.card),
    content = content,
)

/** Fill: the one action a screen is for. Plain: a choice beside it. Quiet: a word that can be pressed. Danger: it stops, denies or deletes. */
enum class KitKey { Fill, Plain, Quiet, Danger }

@Composable
fun KitButton(label: String, kind: KitKey, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    val face = when { kind == KitKey.Quiet -> Color.Transparent; kind == KitKey.Fill && enabled -> Kit.accent; else -> Kit.well }
    val ink = when { !enabled -> Kit.dim; kind == KitKey.Fill -> Kit.onAccent; kind == KitKey.Quiet -> Kit.accent; kind == KitKey.Danger -> Kit.bad; else -> Kit.text }
    // the press is 48 dp high, the face inside it 42: neighbours stay apart without a gap that cannot be hit
    Box(modifier.heightIn(min = Kit.touch).clip(CircleShape).clickable(enabled = enabled, role = Role.Button, onClick = onClick).padding(vertical = 3.dp).clip(CircleShape).background(face)
        .heightIn(min = 42.dp).padding(horizontal = if (kind == KitKey.Quiet) Kit.small else Kit.gutter, vertical = 6.dp), contentAlignment = Alignment.Center) {
        Text(streamed(label), color = ink, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

/** One of a few things on the same page, each with how many of it ask for the person. Held and drawn sideways, a part changes places ([move]). */
data class KitPart(val id: String, val title: String, val badge: Int = 0)
@Composable
fun KitSwitch(parts: List<KitPart>, chosen: String, tag: String, modifier: Modifier = Modifier, move: ((from: Int, to: Int) -> Unit)? = null, choose: (String) -> Unit) {
    Row(modifier.fillMaxWidth().clip(CircleShape).background(Kit.well).selectableGroup().testTag(tag)) {
        parts.forEachIndexed { i, p ->
            val on = p.id == chosen
            val held = if (move == null) Modifier else Modifier.pointerInput(parts) {
                var dx = 0f
                detectDragGesturesAfterLongPress(onDragStart = { dx = 0f }, onDragCancel = { dx = 0f },
                    onDragEnd = { val to = i + if (dx > 0) 1 else -1; if (abs(dx) > size.width / 2 && to in parts.indices) move(i, to); dx = 0f },
                    onDrag = { _, d -> dx += d.x })
            }
            Row(held.weight(1f).heightIn(min = Kit.touch).clip(CircleShape).selectable(on, role = Role.Tab) { choose(p.id) }.padding(3.dp).clip(CircleShape).background(if (on) Kit.raised else Color.Transparent)
                .heightIn(min = 42.dp).padding(horizontal = Kit.small).testTag("$tag.${p.id}"), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
                Text(streamed(p.title), Modifier.weight(1f, fill = false), color = if (on) Kit.text else Kit.dim, fontFamily = BpUi, fontSize = 14.sp, fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (p.badge > 0) Text("${p.badge}", Modifier.padding(start = 6.dp), color = Kit.bad, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
            }
        }
    }
}

/** A list's head over its card: a word in plain case, how many, and the one thing to do with the whole list. */
@Composable
fun KitHead(title: String, modifier: Modifier = Modifier, count: Int? = null, note: String = "", noteColor: Color = Kit.dim, open: Boolean? = null, action: String = "", actionTag: String = "", act: () -> Unit = {}) {
    Row(modifier.fillMaxWidth().heightIn(min = Kit.touch).padding(start = Kit.gutter, end = Kit.small), verticalAlignment = Alignment.CenterVertically) {
        Text(streamed(title), Modifier.semantics { heading() }, color = Kit.text, fontFamily = BpUi, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (count != null) Text("$count", Modifier.padding(start = 7.dp), color = Kit.dim, fontFamily = BpUi, fontSize = 15.sp, maxLines = 1)
        if (open != null) Icon(if (open) Icons.Default.ExpandMore else Icons.Default.ChevronRight, if (open) Msg.common_hide else Msg.common_show, tint = Kit.dim, modifier = Modifier.padding(start = 4.dp).size(20.dp))
        Text(streamed(note), Modifier.weight(1f).padding(start = Kit.small), color = noteColor, fontFamily = BpUi, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (action.isNotEmpty()) KitButton(action, KitKey.Quiet, Modifier.testTag(actionTag), onClick = act)
    }
}

/** "7 more", at the foot of a card. */
@Composable
fun KitMore(label: String, modifier: Modifier = Modifier, start: Dp = Kit.gutter, press: () -> Unit) =
    Box(modifier.fillMaxWidth().clickable(role = Role.Button, onClick = press).heightIn(min = Kit.touch).padding(start = start, end = Kit.gutter), contentAlignment = Alignment.CenterStart) {
        Text(streamed(label), color = Kit.accent, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }

/** The rows of one card. `rule`: where the line over the next row starts, under this row's words. */
class KitRows internal constructor() {
    internal class Row(val key: String, val rule: Dp, val content: @Composable () -> Unit)
    internal val all = ArrayList<Row>()
    fun row(key: String, rule: Dp = Kit.gutter, content: @Composable () -> Unit) { all += Row(key, rule, content) }
}

/** A lazy page as heads, cards of rows, and things that stand alone. It is made before it is drawn, so a place in it can be found by key ([indexOf]). */
class KitFeed {
    internal class Entry(val key: String, val kind: Int, val content: @Composable () -> Unit)
    internal val all = ArrayList<Entry>()
    fun indexOf(key: String) = all.indexOfFirst { it.key == key }
    fun item(key: String, content: @Composable () -> Unit) { all += Entry(key, 0, content) }
    fun group(build: KitRows.() -> Unit) {
        val rows = KitRows().apply(build).all
        rows.forEachIndexed { i, r ->
            val first = i == 0; val last = i == rows.lastIndex
            all += Entry(r.key, 1) { KitCardPart(first, last, r.rule, r.content) }
        }
    }
}
fun LazyListScope.kitFeed(feed: KitFeed) = items(feed.all, key = { it.key }, contentType = { it.kind }) { it.content() }

/** A piece of a card: round where the card starts and ends, a hairline where it goes on. */
@Composable
fun KitCardPart(first: Boolean = true, last: Boolean = true, rule: Dp = Kit.gutter, content: @Composable () -> Unit) {
    val top = if (first) Kit.cardCorner else 0.dp; val low = if (last) Kit.cardCorner else 0.dp
    Column(Modifier.fillMaxWidth().padding(horizontal = Kit.side).clip(if (first || last) RoundedCornerShape(top, top, low, low) else RectangleShape).background(Kit.card)) {
        content()
        if (!last) Box(Modifier.fillMaxWidth().padding(start = rule).height(1.dp).background(Kit.line.copy(alpha = .6f)))
    }
}
