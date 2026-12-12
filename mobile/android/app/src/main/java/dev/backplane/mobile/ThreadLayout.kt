package dev.backplane.mobile

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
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
    Layout(modifier = modifier.clipToBounds(), measurePolicy = threadMeasurePolicy, content = {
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

private enum class PanelRow { OWN, OUTGOING, VOICE, FIELD }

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

    // With three rows on a narrow phone, panels can share the voice row and
    // leave the full outgoing row for Reply, the count and a removable video.
    val twoRows = h < 3 * target
    val landscape = width >= 480.dp.roundToPx() && h < 5 * target
    val shared = twoRows || landscape
    val threeRows = !shared && h < 4 * target
    val edge = if (twoRows && !landscape) 0 else inset
    val stripWidth = w - 2 * edge
    val minOutgoing = 4 * target // jump, dismiss, play, remove
    val minPanel = target + 2 * inset // one queue action plus its padding

    // On separate rows voice needs to share with panels only if outgoing is active.
    // On a shared row measure voice first so an empty strip costs nothing.
    val fullRow = if (shared) null else slot(3, target, width)
    val shareVoice = threeRows && fullRow != null && fullRow.height > 0
    val voiceWidth = when {
        twoRows -> {
            // Stop, Undo / Keep talking, the status dot and both gaps.
            val buttons = 2 * target + 8.dp.roundToPx() + 2 * 4.dp.roundToPx()
            // VoiceControls leaves 120dp for status and Stop before sizing the timed button.
            val preferred = maxOf(120.dp.roundToPx() + target, stripWidth / 3)
            (stripWidth - minOutgoing).coerceIn(buttons, preferred)
        }
        shareVoice -> maxOf(3 * target, w / 2 - 2 * inset)
        landscape -> width / 2
        else -> width
    }
    val voice = slot(4, target, minOf(stripWidth, voiceWidth))
    val available = stripWidth - voice.width
    val outgoingWidth = if (twoRows && available >= minOutgoing + minPanel) {
        // Leave a third for panels unless the four actions need some of it.
        maxOf(minOutgoing, 2 * (stripWidth / 3) - voice.width)
    } else available
    val outgoing = fullRow ?: slot(3, target, outgoingWidth)
    val pinned = if (shared) maxOf(outgoing.height, voice.height) else outgoing.height + voice.height
    val inline = h < 4 * target || h - pinned < (if (landscape) 4 else 3) * target
    val above = (h - pinned - if (inline) target else 2 * target).coerceAtLeast(0)

    // When both strips fill the top row, put the scroller beside the field
    // instead of squeezing the suggestions and queue into a zero-width slot.
    val panelRow = when {
        shareVoice && voice.height > 0 -> PanelRow.VOICE
        !twoRows || pinned == 0 -> PanelRow.OWN
        available - outgoing.width >= minPanel -> PanelRow.OUTGOING
        else -> PanelRow.FIELD
    }
    val panelLimit = (above - target).coerceIn(minOf(above, target), maxOf(4 * target, above / 2))
    val panels = when (panelRow) {
        PanelRow.OWN -> slot(2, panelLimit)
        PanelRow.VOICE -> slot(2, target, w - voice.width)
        PanelRow.OUTGOING -> slot(2, target, available - outgoing.width)
        PanelRow.FIELD -> slot(2, target, minOf(w, minPanel))
    }
    val panelHeight = if (panelRow == PanelRow.OWN) panels.height else 0
    val remaining = above - panelHeight
    val header = slot(0, remaining)
    val spare = remaining - header.height

    // Usage becomes a 48dp button beside the field before it could squeeze the field out.
    val compact = inline || spare < target
    val usage = slot(6, target, if (compact) target else width)
    val meter = if (compact) usage.width else 0
    val send = slot(8, target, width / 3)
    val besideField = panelRow == PanelRow.FIELD && panels.height > 0
    val start = if (besideField) panels.width else inset
    val end = if (besideField) w else w - inset
    val fieldWidth = if (inline) {
        // At least one entire tool, including the gap at the end of the scroller.
        minOf(width / 2, end - start - meter - send.width - target - 4.dp.roundToPx())
    } else width - meter
    val room = spare - if (compact) 0 else usage.height
    val gap = minOf(room / 2, 8.dp.roundToPx())
    val editor = slot(5, if (inline) target else target + room - 2 * gap, fieldWidth)
    val toolsStart = if (inline) editor.width + meter else 0
    val tools = slot(7, target, end - start - send.width - toolsStart)
    val historyHeight = room - 2 * gap - if (inline) 0 else editor.height - target
    val history = children[1].measure(Constraints.fixed(w, historyHeight))
    layout(w, h) {
        header.placeRelative(0, 0)
        history.placeRelative(0, header.height)
        val y = header.height + history.height
        // Keep full-size hit areas disjoint while the IME is animating. Clip
        // the bottom row at the window edge and withhold Send until it fits.
        val bottom = maxOf(pinned, h - target)
        val stripY = y + panelHeight
        val stripX = if (panelRow == PanelRow.OUTGOING) edge + panels.width else edge
        when (panelRow) {
            PanelRow.OWN -> panels.placeRelative(0, y)
            PanelRow.VOICE -> panels.placeRelative(0, y + outgoing.height)
            PanelRow.OUTGOING -> panels.placeRelative(edge, y)
            PanelRow.FIELD -> panels.placeRelative(0, bottom)
        }
        outgoing.placeRelative(stripX, stripY)
        when {
            panelRow == PanelRow.VOICE -> voice.placeRelative(w - voice.width, stripY + outgoing.height)
            shared -> voice.placeRelative(stripX + outgoing.width, stripY)
            else -> voice.placeRelative(stripX, stripY + outgoing.height)
        }

        val fieldY = if (inline) bottom else stripY + pinned + gap
        editor.placeRelative(start, fieldY)
        if (compact) usage.placeRelative(start + editor.width, fieldY)
        else usage.placeRelative(inset, bottom - usage.height)
        tools.placeRelative(start + toolsStart, bottom)
        val outgoingFits = outgoing.height == 0 || outgoing.width >= minOutgoing
        if (h >= pinned + target && editor.width >= target && outgoingFits) {
            send.placeRelative(end - send.width, bottom)
        }
    }
}
