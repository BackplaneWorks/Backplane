package dev.backplane.mobile

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.MeasurePolicy
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp

/** Bounded scrolling above and below the history. Outgoing items and timed actions stay outside both stacks. */
@Composable
internal fun ThreadLayout(
    modifier: Modifier,
    header: @Composable ColumnScope.() -> Unit,
    history: @Composable () -> Unit,
    panels: @Composable ColumnScope.() -> Unit,
    outgoing: @Composable () -> Unit,
    voice: @Composable () -> Unit,
    editor: @Composable () -> Unit,
    usage: @Composable () -> Unit,
    tools: @Composable RowScope.(Boolean) -> Unit,
    send: @Composable () -> Unit,
) {
    Layout(modifier = modifier, measurePolicy = threadMeasurePolicy, content = {
        Column(Modifier.verticalScroll(rememberScrollState()), content = header)
        Column {
            Box(Modifier.weight(1f)) { history() }
            DLine()
        }
        Column(Modifier.verticalScroll(rememberScrollState()), content = panels)
        Box { outgoing() }
        Box { voice() }
        Box(propagateMinConstraints = true) { editor() }
        Box { usage() }
        BoxWithConstraints {
            // Five 48dp controls and their gaps. Let longer labels scroll without taking space from Send.
            val compact = maxWidth < 324.dp
            val gap = if (maxWidth < 260.dp) 2.dp else 4.dp
            Row(Modifier.height(48.dp).horizontalScroll(rememberScrollState()).padding(end = gap),
                horizontalArrangement = Arrangement.spacedBy(gap), verticalAlignment = Alignment.CenterVertically) { tools(compact) }
        }
        Box { send() }
    })
}

// Measure once, from the actual window after insets. Keep the same editor node (and IME session)
// across resizes. A short landscape window puts the editor beside the toolbar and shares the row above.
internal val threadMeasurePolicy = MeasurePolicy { children, constraints ->
    val w = constraints.maxWidth
    val h = constraints.maxHeight
    val target = composerMinHeight.roundToPx()
    val inset = 12.dp.roundToPx()
    val width = (w - 2 * inset).coerceAtLeast(0)
    fun slot(i: Int, limit: Int, space: Int = w) =
        children[i].measure(Constraints(maxWidth = space.coerceAtLeast(0), maxHeight = limit.coerceAtLeast(0)))

    // Before giving space to the header, queue or suggestions, reserve one row per active
    // strip and one each for the editor and actions. Share rows on a very short window.
    val wide = h < 5 * target && (width >= 480.dp.roundToPx() || h < 4 * target)
    val split = wide && h < 3 * target
    val part = when {
        split -> width / 3
        wide -> width / 2
        else -> width
    }
    // A reply and a video can each have two independent actions. Account for side navigation insets.
    val outgoingWidth = if (split) maxOf(part, minOf(4 * target, width / 2)) else part
    val outgoing = slot(3, target, outgoingWidth)
    val voice = slot(4, target, part)
    val pinned = if (wide) maxOf(outgoing.height, voice.height) else outgoing.height + voice.height
    val inline = h - pinned < (if (wide) 4 else 3) * target
    val above = (h - pinned - if (inline) target else 2 * target).coerceAtLeast(0)

    // Leave at least one full target for each scroller when possible. In the shortest
    // landscape case the panel viewport sits alongside the outgoing and voice strips.
    val beside = split && pinned > 0
    val panelLimit = (above - target).coerceIn(minOf(above, target), maxOf(4 * target, above / 2))
    val panels = if (beside) slot(2, pinned, width - outgoing.width - voice.width) else slot(2, panelLimit)
    val remaining = above - if (beside) 0 else panels.height
    val header = slot(0, remaining)
    val spare = remaining - header.height

    // Usage becomes a 48dp button beside the field before it could squeeze the field out.
    val compact = inline || spare < target
    val usage = slot(6, target, if (compact) target else width)
    val meter = if (compact) usage.width else 0
    val send = slot(8, target, width / 3)
    val fieldWidth = if (inline) {
        // At least one entire tool, including the gap at the end of the scroller.
        minOf(width / 2, width - meter - send.width - target - 4.dp.roundToPx())
    } else width - meter
    val room = spare - if (compact) 0 else usage.height
    val gap = minOf(room / 2, 8.dp.roundToPx())
    val editor = slot(5, if (inline) target else target + room - 2 * gap, fieldWidth)
    val toolsStart = if (inline) editor.width + meter else 0
    val tools = slot(7, target, width - send.width - toolsStart)
    val historyHeight = room - 2 * gap - if (inline) 0 else editor.height - target
    val history = children[1].measure(Constraints.fixed(w, historyHeight))
    layout(w, h) {
        header.placeRelative(0, 0)
        history.placeRelative(0, header.height)
        val y = header.height + history.height
        panels.placeRelative(if (beside) inset else 0, y)
        val stripY = if (beside) y else y + panels.height
        val stripX = if (beside) inset + panels.width else inset
        outgoing.placeRelative(stripX, stripY)
        if (wide) voice.placeRelative(stripX + outgoing.width, stripY)
        else voice.placeRelative(stripX, stripY + outgoing.height)

        val bottom = h - target
        val fieldY = if (inline) bottom else stripY + pinned + gap
        editor.placeRelative(inset, fieldY)
        if (compact) usage.placeRelative(inset + editor.width, fieldY)
        else usage.placeRelative(inset, bottom - usage.height)
        tools.placeRelative(inset + toolsStart, bottom)
        // During an inset transition even two rows can be physically impossible. Never expose
        // a Send target over an outgoing item or a timed action.
        if (bottom >= pinned) send.placeRelative(w - inset - send.width, bottom)
    }
}
