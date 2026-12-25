package dev.backplane.mobile

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

/** Keep the dock a sibling of the weighted list, above any composer or asks.
 * Only motion changes intent. A new last row, IME or image resize can all
 * make canScrollForward true while the reader is still following. */
@Composable
internal fun ChatFooter(
    id: String, state: LazyListState, tail: String, tag: String,
    follow: MutableState<Boolean> = remember(id) { mutableStateOf(true) },
) {
    var previous by remember(id) { mutableStateOf(tail) }
    var unread by remember(id) { mutableStateOf(false) }
    var pinned by follow
    val scope = rememberCoroutineScope()
    LaunchedEffect(id, state) {
        snapshotFlow { state.isScrollInProgress to state.canScrollForward }.collect { (moving, more) ->
            pinned = ThreadScroll.shouldFollow(pinned, moving, more)
        }
    }
    LaunchedEffect(id, tail, pinned) {
        unread = chatUnread(unread, previous, tail, pinned)
        previous = tail
    }
    // Re-evaluate on idle, including the final delta delivered during a fling.
    LaunchedEffect(id, pinned, state.isScrollInProgress, state.canScrollForward, tail) {
        if (ThreadScroll.canFollowTail(pinned, state.isScrollInProgress) && state.canScrollForward) {
            state.chatEnd()
        }
    }
    AnimatedVisibility(visible = !pinned && state.canScrollForward) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            val ink = if (unread) dcs.primary else dcs.onSurface
            Row(Modifier.heightIn(min = 48.dp).testTag("$tag.bottom").clickable {
                scope.launch {
                    state.chatEnd()
                    pinned = true
                }
            }.padding(vertical = 6.dp).background(dcs.surfaceContainerHigh)
                .border(1.dp, if (unread) ink else dcs.outlineVariant).padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically) {
                DMono("↓ " + Msg.native_thread_latest, ink, 13)
                if (unread) Box(Modifier.padding(start = 8.dp).size(6.dp).background(ink))
            }
        }
    }
}

internal fun chatUnread(unread: Boolean, previous: String, tail: String, pinned: Boolean) =
    !pinned && tail.isNotEmpty() && (unread || previous.isNotEmpty() && previous != tail)

internal suspend fun LazyListState.chatEnd() {
    val last = layoutInfo.totalItemsCount - 1
    if (last >= 0) scrollToItem(last, Int.MAX_VALUE)
}

@Composable
internal fun chatList(id: String) = key(id) { rememberLazyListState() }
