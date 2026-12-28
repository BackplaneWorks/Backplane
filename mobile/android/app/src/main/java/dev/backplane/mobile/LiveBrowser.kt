package dev.backplane.mobile

import android.graphics.BitmapFactory
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.*
import androidx.compose.ui.unit.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import org.json.JSONObject
import kotlin.math.roundToInt

/** The thread subscribes to metadata only. The visible page renews its lease even when perfectly still. */
internal class BrowserPane(private val thread: String) {
    var owner = thread
    var drive by mutableStateOf("")
    var ready by mutableStateOf(false)
    var url by mutableStateOf("")
    var title by mutableStateOf("")
    var frame by mutableStateOf<ImageBitmap?>(null)
    var unavailable by mutableStateOf(false)
    var error by mutableStateOf("")
    var switching by mutableStateOf(false)
    /** The person may work on the page. Their first input takes it over; while a task is being taught it is not this phone's. */
    val open get() = ready && !switching && drive != "teach"
    val driving get() = ready && drive == "takeover"
    private val shots = Channel<Unit>(Channel.CONFLATED)
    fun refresh() { shots.trySend(Unit) }

    private fun tabs(raw: String) {
        val rows = runCatching { JSONObject(raw).optJSONArray("tabs") }.getOrNull()
        val active = rows?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.firstOrNull { it.optBoolean("active") } }
        url = active?.optString("url").orEmpty()
        title = active?.optString("title").orEmpty()
    }
    fun receive(info: JSONObject) {
        if (info.has("browser.tabs.$owner")) tabs(info.optString("browser.tabs.$owner"))
        if (info.has("drive.$owner")) drive = info.optString("drive.$owner")
    }

    private val generation = DataClient.browserGeneration
    suspend fun watch(show: Boolean) {
        if (DataClient.conn != DataClient.Conn.ONLINE) return
        var sub = 0
        try {
            if (DataClient.has("browserTabs")) {
                while (true) {
                    // Keep the sub id even if the user leaves while subscribe is in flight.
                    val r = withContext(NonCancellable) {
                        runCatching { DataClient.call("subscribe", JSONObject().put("topic", "browser").put("thread", thread)) }.getOrNull()
                    }
                    if (r != null) {
                        sub = r.optInt("sub")
                        owner = r.optString("owner", thread)
                        drive = r.optString("drive"); tabs(r.optString("tabs"))
                        break
                    }
                    unavailable = true
                    delay(1800)
                }
            }
            currentCoroutineContext().ensureActive()
            if (generation != DataClient.browserGeneration) return
            DataClient.browserPanes.add(this)
            ready = true; unavailable = false
            if (!show) awaitCancellation()
            refresh()
            while (currentCoroutineContext().isActive && generation == DataClient.browserGeneration) {
                withTimeoutOrNull(1400) { shots.receive() }
                // Only one fetch and decode at a time. Any newer shot waits in the conflated channel.
                val bytes = DataClient.screenBytes(owner)
                val image = bytes?.let { withContext(Dispatchers.Default) { BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() } }
                unavailable = image == null
                if (image != null) frame = image
            }
        } finally {
            ready = false
            DataClient.browserPanes.remove(this)
            if (sub != 0 && generation == DataClient.browserGeneration && DataClient.conn == DataClient.Conn.ONLINE) {
                DataClient.scope.launch { runCatching { DataClient.call("unsubscribe", JSONObject().put("sub", sub)) } }
            }
        }
    }

    private val queue = ArrayDeque<Pair<String, JSONObject>>()
    private var sending = false
    private val claim = BrowserClaim()
    fun send(op: String, fields: JSONObject.() -> Unit = {}) {
        if (!open || DataClient.conn != DataClient.Conn.ONLINE) return
        when (op) {
            "answer" -> switching = true
            "viewport" -> if (!driving) return // the page's size is not input
            else -> if (claim.due(driving, android.os.SystemClock.elapsedRealtime())) queue.addLast("takeover" to JSONObject())
        }
        val args = JSONObject().apply(fields)
        val last = queue.lastOrNull()
        if (op == "scroll" && last?.first == op) {
            for (axis in listOf("dx", "dy")) args.put(axis, last.second.optDouble(axis) + args.optDouble(axis))
            queue.removeLast()
        }
        if (op == "mouse" && args.optString("type") == "move" && last?.second?.optString("type") == "move") queue.removeLast()
        queue.addLast(op to args)
        if (sending) return
        sending = true; error = ""
        DataClient.scope.launch {
            try {
                while (queue.isNotEmpty() && generation == DataClient.browserGeneration && DataClient.conn == DataClient.Conn.ONLINE) {
                    val (action, params) = queue.removeFirst()
                    if (action == "answer") {
                        DataClient.call("ask.answer", params.put("thread", thread))
                        continue
                    }
                    DataClient.browser(thread, action) { params.keys().forEach { put(it, params.get(it)) } }
                    if (action == "takeover") { claim.settled(); if (drive != "teach") drive = "takeover" }
                }
            } catch (e: Exception) {
                error = e.message.orEmpty(); queue.clear(); claim.settled()
            } finally { sending = false; switching = false }
        }
    }
}

@Composable
private fun rememberPane(thread: String, show: Boolean, retry: Int = 0): BrowserPane {
    val visible = !show || DataClient.foreground
    val pane = remember(thread, DataClient.usingKey, DataClient.conn, visible, retry) { BrowserPane(thread) }
    LaunchedEffect(pane) { if (visible) pane.watch(show) }
    return pane
}

private fun pause(thread: String) = DataClient.entries[thread]?.lastOrNull { it.ask?.kind == "browser" && it.ask.open }?.ask

@Composable
internal fun BrowserEntry(thread: DThread, open: () -> Unit) {
    val page = rememberPane(thread.id, false)
    val ask = pause(thread.id)
    if (ask != null || page.drive.isNotEmpty() || page.url.isNotEmpty()) {
        Row(Modifier.fillMaxWidth().background(dcs.primary.copy(alpha = 0.09f)).clickable(onClick = open)
            .testTag("browser.open").heightIn(min = 46.dp).padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Default.Language, null, tint = dcs.primary)
            DText(Msg.bots_tab_browser, dcs.primary, 14, bold = true)
            DText(when { ask != null -> Msg.state_needsyou; page.driving -> Msg.teach_youhave; else -> streamed(page.title.ifBlank { page.url }) },
                dcs.onSurfaceVariant, 13, Modifier.weight(1f), lines = 1)
            Icon(Icons.Default.ChevronRight, null, tint = dcs.primary)
        }
    }
}

@Composable
internal fun BrowserTab(thread: DThread, back: () -> Unit, standalone: Boolean = false) {
    var retry by remember { mutableIntStateOf(0) }
    val page = rememberPane(thread.id, true, retry)
    val online = DataClient.conn == DataClient.Conn.ONLINE
    val control = online && page.open
    var address by remember(page) { mutableStateOf("") }
    var editing by remember(page) { mutableStateOf(false) }
    var typing by remember(page, control) { mutableStateOf(false) }
    var box by remember { mutableStateOf(IntSize.Zero) }
    val focus = LocalFocusManager.current
    val density = LocalDensity.current.density
    val ask = pause(thread.id)
    var review by remember(page, ask?.id, control) { mutableStateOf(false) }
    if (review && ask != null) {
        AlertDialog(onDismissRequest = { review = false },
            text = { Text(streamed(ask.question)) },
            confirmButton = {
                Column {
                    for (choice in ask.options) {
                        TextButton({
                            review = false
                            page.send("answer") { put("ask", ask.id); put("answer", choice.id) }
                        }, Modifier.testTag("browser.answer." + choice.id)) {
                            Text(when (choice.id) {
                                "confirm" -> Msg.teach_choice_confirm
                                "continue" -> Msg.teach_choice_continue
                                "skip" -> Msg.teach_choice_skip
                                "stop" -> Msg.teach_choice_stop
                                else -> streamed(choice.label)
                            })
                        }
                    }
                }
            },
            dismissButton = { TextButton({ review = false }) { Text(Msg.common_cancel) } })
    }
    LaunchedEffect(page.url, editing) { if (!editing) address = page.url }
    // The hub gives the page its own size back with the hand-back: each takeover fits it to this phone again.
    LaunchedEffect(control && page.driving, box, density, page) {
        if (control && page.driving && box.width >= 64 * density && box.height >= 64 * density) {
            delay(180)
            page.send("viewport") {
                put("width", (box.width / density).roundToInt()); put("height", (box.height / density).roundToInt()); put("mobile", true)
            }
        }
    }
    fun go() {
        if (address.isNotBlank()) { page.send("navigate") { put("url", pageUrl(address)) }; focus.clearFocus() }
    }
    BackHandler(typing || editing) { typing = false; focus.clearFocus() }
    Column(Modifier.fillMaxSize().imePadding().background(dcs.surface)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (standalone) IconButton(back, Modifier.testTag("browser.close")) { Icon(Icons.Default.Close, Msg.common_close) }
            Box(Modifier.weight(1f).background(dcs.surfaceVariant, RoundedCornerShape(12.dp)).padding(horizontal = 10.dp, vertical = 11.dp)) {
                if (control && !DataClient.streamer) {
                    BasicTextField(address, { address = it }, Modifier.fillMaxWidth().testTag("browser.url").onFocusChanged {
                        editing = it.isFocused; if (editing) typing = false
                    }, singleLine = true, textStyle = LocalTextStyle.current.copy(color = dcs.onSurface, fontSize = 14.sp),
                        cursorBrush = SolidColor(dcs.primary), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri,
                            autoCorrectEnabled = false, imeAction = ImeAction.Go), keyboardActions = KeyboardActions(onGo = { go() }))
                } else SelectionContainer { DText(streamed(page.url.ifBlank { Msg.bots_tab_browser }), size = 14, lines = 1) }
            }
            when {
                editing && control -> DBtn(Msg.common_go, true, address.isNotBlank(), Modifier.testTag("browser.go")) { go() }
                page.drive == "teach" -> DText(Msg.gpui_browser_recording)
                ask != null -> DBtn(Msg.teach_choice_continue, true, control, Modifier.testTag("browser.answer")) { typing = false; review = true }
                page.ready -> DText(if (page.driving) Msg.secret_you else Msg.model_col_agent, dcs.onSurfaceVariant, 13,
                    Modifier.padding(horizontal = 6.dp).testTag("browser.driver"))
            }
        }
        if (ask != null) DText(streamed(ask.question), dcs.onSurface, 13, Modifier.padding(horizontal = 16.dp, vertical = 6.dp), lines = 2)
        if (page.error.isNotEmpty()) DText(Tr.t(page.error), dcs.error, 13, Modifier.padding(8.dp))
        Box(Modifier.weight(1f).fillMaxWidth().background(dcs.background).onSizeChanged { box = it }, contentAlignment = Alignment.Center) {
            val frame = page.frame
            when {
                !online || page.unavailable -> Column(Modifier.padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    DText(if (online) Msg.web_browser_unavailable else Msg.web_browser_interrupted)
                    if (online) TextButton({ retry++ }) { Text(Msg.tools_retry) }
                }
                frame == null -> CircularProgressIndicator()
                else -> BrowserSurface(page, frame, control)
            }
        }
        HorizontalDivider()
        when {
            typing -> BrowserKeyboard(page) { typing = false }
            control -> Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton({ page.send("toolbar") { put("command", "back") } }, Modifier.testTag("browser.back")) { Icon(Icons.Default.ChevronLeft, Msg.tour_back) }
                IconButton({ page.send("toolbar") { put("command", "forward") } }, Modifier.testTag("browser.forward")) { Icon(Icons.Default.ChevronRight, Msg.viewer_sch_forward) }
                IconButton({ page.send("toolbar") { put("command", "reload") } }, Modifier.testTag("browser.reload")) { Icon(Icons.Default.Refresh, Msg.common_reload) }
                Spacer(Modifier.weight(1f))
                val clipboard = LocalClipboardManager.current
                IconButton({ clipboard.getText()?.text?.let { page.send("type") { put("text", it) } } }, Modifier.testTag("browser.paste")) { Icon(Icons.Default.ContentPaste, Msg.android_paste) }
                IconButton({ focus.clearFocus(); typing = true }, Modifier.testTag("browser.keyboard")) { Icon(Icons.Default.Keyboard, Msg.native_key_keyboard) }
            }
            else -> DText(if (page.drive == "teach") Msg.gpui_browser_recording else Msg.web_browser_agent,
                dcs.onSurfaceVariant, 13, Modifier.align(Alignment.CenterHorizontally).padding(12.dp))
        }
    }
}

@Composable
private fun BrowserKeyboard(page: BrowserPane, hide: () -> Unit) {
    val focus = remember { FocusRequester() }
    val empty = TextFieldValue(BrowserInput.SENTINEL, TextRange(1))
    var input by remember { mutableStateOf(empty) }
    var committed by remember { mutableStateOf(BrowserInput.SENTINEL) }
    fun press(key: String) = page.send("press") { put("key", key) }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        BasicTextField(input, { v ->
            // An IME can send several cumulative edits before Compose draws again.
            // Compare with the last commit, never with an intermediate candidate.
            input = v
            if (v.composition == null) {
                for ((op, value) in BrowserInput.keys(committed, v.text)) {
                    if (op == "type") page.send("type") { put("text", value) } else press(value)
                }
                committed = BrowserInput.next(v.text)
                if (committed != v.text) input = empty
            }
        }, Modifier.padding(start = 8.dp).width(22.dp).focusRequester(focus).testTag("browser.keys")
            .onPreviewKeyEvent { event ->
                if (event.type != KeyEventType.KeyDown || input.composition != null) return@onPreviewKeyEvent false
                val key = when (event.key) {
                    Key.Enter, Key.NumPadEnter -> "Enter"
                    Key.Tab -> "Tab"
                    Key.DirectionLeft -> "ArrowLeft"
                    Key.DirectionRight -> "ArrowRight"
                    Key.DirectionUp -> "ArrowUp"
                    Key.DirectionDown -> "ArrowDown"
                    else -> return@onPreviewKeyEvent false
                }
                press(key)
                true
            },
            textStyle = LocalTextStyle.current.copy(color = androidx.compose.ui.graphics.Color.Transparent), cursorBrush = SolidColor(dcs.primary),
            singleLine = true, visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false, imeAction = ImeAction.Send),
            keyboardActions = KeyboardActions(onSend = { press("Enter") }))
        Row(Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
            for ((label, key) in BrowserInput.keyButtons) {
                IconButton({ press(key) }, Modifier.testTag("browser.key.$key")) { Text(label) }
            }
        }
        IconButton(hide, Modifier.testTag("browser.hide")) { Icon(Icons.Default.KeyboardHide, Msg.android_done) }
    }
    LaunchedEffect(Unit) { focus.requestFocus() }
}

@Composable
private fun BrowserSurface(page: BrowserPane, image: ImageBitmap, control: Boolean) {
    var feedback by remember { mutableStateOf<Offset?>(null) }
    LaunchedEffect(feedback) { if (feedback != null) { delay(230); feedback = null } }
    // The gesture target has exactly the image bounds. Letterbox taps never hit an edge pixel.
    Box(Modifier.aspectRatio(image.width.toFloat() / image.height).testTag("browser.frame")
        .pointerInput(page, control) {
            if (!control) return@pointerInput
            coroutineScope {
                var fling: Job? = null
                var lastTime = -1000L
                var last = Offset.Zero
                fun JSONObject.point(p: Offset) {
                    val (x, y) = BrowserInput.point(p.x.toDouble(), p.y.toDouble(), size.width.toDouble(), size.height.toDouble())
                    put("x", x); put("y", y)
                }
                fun mouse(p: Offset, type: String) = page.send("mouse") { point(p); put("type", type) }
                fun wheel(p: Offset, d: Offset) = page.send("scroll") {
                    point(p); put("shown", size.width); put("dx", -d.x.toDouble()); put("dy", -d.y.toDouble())
                }
                // A trackpad or mouse wheel can scroll without a pointer down.
                launch {
                    awaitPointerEventScope {
                        while (true) {
                            val event = awaitPointerEvent()
                            if (event.type != PointerEventType.Scroll) continue
                            for (change in event.changes) {
                                wheel(change.position, change.scrollDelta * -48.dp.toPx())
                                change.consume()
                            }
                        }
                    }
                }
                awaitEachGesture {
                    val down = awaitFirstDown()
                    fling?.cancel(); down.consume()
                    val velocity = VelocityTracker()
                    velocity.addPosition(down.uptimeMillis, down.position)
                    var prev = down.position
                    var dragging = false
                    var mouseDown = false
                    try {
                        while (true) {
                            val event = awaitPointerEvent()
                            val c = event.changes.singleOrNull() ?: break
                            if (c.id != down.id || c.isConsumed) break
                            val p = c.position
                            c.consume()
                            velocity.addPosition(c.uptimeMillis, p)
                            if (!dragging && (p - down.position).getDistance() >= viewConfiguration.touchSlop) {
                                dragging = true; lastTime = -1000L
                                mouseDown = c.uptimeMillis - down.uptimeMillis > 420
                                if (mouseDown) mouse(down.position, "down")
                            }
                            if (dragging && p != prev) {
                                if (mouseDown) mouse(p, "move") else wheel(down.position, p - prev)
                                prev = p
                            }
                            if (!c.pressed) {
                                if (!dragging) {
                                    val second = c.uptimeMillis - lastTime < 320 && (p - last).getDistance() < 22.dp.toPx()
                                    page.send("click") { point(p); put("secondTap", second) }
                                    lastTime = if (second) -1000L else c.uptimeMillis
                                    last = p; feedback = p
                                } else if (!mouseDown) {
                                    val v = velocity.calculateVelocity()
                                    var delta = Offset(v.x, v.y) * 0.024f
                                    delta *= minOf(1f, size.height * 0.22f / maxOf(1f, delta.getDistance()))
                                    fling = launch {
                                        while (isActive && delta.getDistance() > 1f) {
                                            wheel(down.position, delta); delta *= 0.84f; delay(24)
                                        }
                                    }
                                }
                                break
                            }
                        }
                    } finally { if (mouseDown) mouse(prev, "up") }
                }
            }
        }) {
        Image(image, Msg.android_browser_page, Modifier.fillMaxSize())
        feedback?.let { pt ->
            Box(Modifier.offset { IntOffset(pt.x.roundToInt() - 16.dp.roundToPx(), pt.y.roundToInt() - 16.dp.roundToPx()) }
                .size(32.dp).background(dcs.primary.copy(alpha = 0.35f), CircleShape).border(2.dp, dcs.surface, CircleShape))
        }
    }
}
