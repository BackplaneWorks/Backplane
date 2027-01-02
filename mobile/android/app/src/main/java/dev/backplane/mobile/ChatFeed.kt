package dev.backplane.mobile

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.MutatePriority
import androidx.compose.foundation.gestures.ScrollableState
import androidx.compose.foundation.gestures.stopScroll
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.launch

/** Keep the dock a sibling of the weighted list, above any composer or asks.
 * Only motion changes intent. A new last row, IME or image resize can all
 * make canScrollForward true while the reader is still following. */
@Composable
internal fun <T> ChatFooter(
    id: String, state: LazyListState, rows: List<T>, tag: String,
    follow: MutableState<Boolean> = remember(id) { mutableStateOf(true) },
    rowId: (T) -> String,
) {
    val tail = rows.lastOrNull()?.let(rowId).orEmpty()
    var previous by remember(id) { mutableStateOf(tail) }
    var unread by remember(id) { mutableIntStateOf(0) }
    var pinned by follow
    val scope = rememberCoroutineScope()
    var jumping by remember(id, state) { mutableStateOf(false) }
    LaunchedEffect(id, state) {
        snapshotFlow { state.isScrollInProgress to state.canScrollForward }.collect { (moving, more) ->
            if (!jumping) pinned = ThreadScroll.shouldFollow(pinned, moving, more)
        }
    }
    LaunchedEffect(id, tail, pinned) {
        unread = chatUnread(unread, previous, rows, pinned, rowId)
        previous = tail
    }
    // Re-evaluate on idle, including the final delta delivered during a fling.
    LaunchedEffect(id, pinned, state.isScrollInProgress, state.canScrollForward, tail) {
        if (!jumping && ThreadScroll.canFollowTail(pinned, state.isScrollInProgress) && state.canScrollForward) {
            state.chatEnd()
        }
    }
    AnimatedVisibility(visible = !pinned && state.canScrollForward) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            val ink = if (unread > 0) dcs.primary else dcs.onSurface
            Row(Modifier.heightIn(min = 48.dp).testTag("$tag.bottom").clickable {
                if (!jumping) scope.launch(start = CoroutineStart.UNDISPATCHED) {
                    jumping = true
                    try {
                        state.jumpToLatest { state.chatEnd() }
                        pinned = true
                    } finally {
                        jumping = false
                    }
                }
            }.padding(vertical = 6.dp).clip(CircleShape).background(dcs.surfaceContainerHigh)
                .border(1.dp, if (unread > 0) ink else dcs.outlineVariant, CircleShape).padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically) {
                val label = if (unread > 0) Msg.native_thread_new(unread) else Msg.native_thread_latest
                DText("↓ $label", ink, 13, lines = 1)
            }
        }
    }
}

internal fun <T> chatUnread(unread: Int, previous: String, rows: List<T>, pinned: Boolean, rowId: (T) -> String): Int {
    if (pinned || rows.isEmpty()) return 0
    val index = rows.indexOfLast { rowId(it) == previous }
    return if (index < 0) unread else unread + rows.lastIndex - index
}

// scrollToItem uses Default priority and can lose to a UserInput drag.
// Release the scroll mutex before the jump, which acquires it again.
internal suspend fun ScrollableState.jumpToLatest(move: suspend () -> Unit) {
    stopScroll(MutatePriority.PreventUserInput)
    move()
}

internal suspend fun LazyListState.chatEnd() {
    val last = layoutInfo.totalItemsCount - 1
    if (last >= 0) scrollToItem(last, Int.MAX_VALUE)
}

@Composable
internal fun chatList(id: String) = key(id) { rememberLazyListState() }
