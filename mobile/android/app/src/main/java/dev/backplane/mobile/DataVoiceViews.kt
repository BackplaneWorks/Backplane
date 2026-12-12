package dev.backplane.mobile

import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.focusable
import androidx.compose.ui.input.key.*
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

private fun JSONArray?.objs(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }

/** The composer's mic chip: red while the hub has a session on. */
@Composable
internal fun MicChip(on: Boolean, held: (Boolean) -> Unit = {}, press: () -> Unit) {
    // a tap starts or stops; held (0.4 s), it is hold-to-talk: `held(true)` when the hold begins, `held(false)` when it is let go
    val hold = Modifier.semantics(mergeDescendants = true) { onClick { press(); true } }
        .onKeyEvent {
            if (it.key != Key.Enter && it.key != Key.NumPadEnter && it.key != Key.DirectionCenter && it.key != Key.Spacebar) false
            else { if (it.type == KeyEventType.KeyUp) press(); true }
        }.focusable().pointerInput(on) {
            detectTapGestures(
                onTap = { press() },
                onLongPress = { held(true) },
                onPress = { tryAwaitRelease(); held(false) },
            )
        }
    Box(Modifier.size(48.dp).clip(dShape).background(if (on) dcs.error else dcs.surfaceVariant).border(BorderStroke(1.dp, if (on) dcs.error else dcs.outlineVariant), dShape).then(hold).testTag("thread.mic"), contentAlignment = Alignment.Center) {
        Icon(if (on) Icons.Default.Stop else Icons.Default.Mic, Msg.android_dictate, tint = if (on) dcs.onError else dcs.onSurfaceVariant, modifier = Modifier.size(18.dp))
    }
}

/** Always on: one tap stops it ("● Listening · Stop"), the same to listen again ("Always on · Listen"). */
@Composable
internal fun AlwaysPill() {
    val stops = DataVoice.always; val paused = DataVoice.alwaysPaused.isNotEmpty()
    Row(Modifier.heightIn(min = 48.dp).clip(dShape).background(dcs.surfaceVariant).border(BorderStroke(1.dp, if (stops) dcs.error else dcs.outlineVariant), dShape).clickable { DataVoice.alwaysToggle() }.padding(horizontal = 8.dp).testTag("voice.always"),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        DDot(if (!stops) dcs.outlineVariant else if (paused) dcs.onSurfaceVariant else dcs.error, 8)
        DMono(if (!stops) Msg.settings_voice_always else if (paused) Msg.voice_always_pill_paused else Msg.voice_always_pill_listening, dcs.onSurfaceVariant, 12)
        DMono(if (stops) Msg.composer_stop else Msg.voice_always_pill_listen, if (stops) dcs.error else dcs.primary, 12)
    }
}

@Composable
private fun VChip(label: String, primary: Boolean = false, tag: String, press: () -> Unit) {
    Box(Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).clip(dShape).background(if (primary) dcs.primary else dcs.surfaceVariant).border(BorderStroke(1.dp, if (primary) dcs.primary else dcs.outlineVariant), dShape).clickable(onClick = press).padding(horizontal = 10.dp).testTag(tag), contentAlignment = Alignment.Center) {
        DMono(Tr.t(label), if (primary) dcs.onPrimary else dcs.onSurface, 12)
    }
}

/** Keep Stop and the short-lived Undo / Keep talking actions out of the scrolling fixes. */
@Composable
internal fun VoiceControls(tid: String) {
    val p = DataVoice.pending?.takeIf { it.tid == tid }
    val counting = DataVoice.countdown == tid
    val v = DataVoice.views[tid]
    val on = v?.optBoolean("on") == true
    if (!on && !counting && p == null) return
    val tag = if (counting) "voice.countdown" else if (p != null) "voice.pending" else "voice.strip"
    BoxWithConstraints(Modifier.fillMaxWidth().height(48.dp).testTag(tag)) {
        val narrow = maxWidth < 280.dp
        // A long translation still leaves space for the sending / cleared status.
        val limit = (maxWidth - if (on) 120.dp else 68.dp).coerceAtLeast(48.dp)
        Row(Modifier.fillMaxSize(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            DDot(if (counting || p?.cmd == "send") dcs.primary else dcs.error, 8)
            val label = when {
                counting -> Msg.voice_eot_sending
                p != null -> if (p.cmd == "send") Msg.voice_cmd_sending else Msg.voice_cmd_cleared
                else -> Tr.t(v?.optString("status").orEmpty())
            }
            // Measure Stop before any translated label, including Keep talking.
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                DMono(label, dcs.onSurfaceVariant, 12, Modifier.weight(1f).testTag("voice.status"))
                if (counting || p != null) {
                    Box(Modifier.widthIn(max = limit)) {
                        if (counting) VChip(Msg.voice_eot_hold, true, "voice.hold") { DataVoice.hold() }
                        else VChip(Msg.voice_cmd_undo, true, "voice.undo") { DataVoice.undo() }
                    }
                } else Box(Modifier.width(72.dp).height(4.dp).background(dcs.outlineVariant).testTag("voice.level")) {
                    Box(Modifier.fillMaxHeight().fillMaxWidth(DataVoice.level / 100f).background(dcs.primary))
                }
            }
            if (on) {
                val stopVoice = { DataVoice.stop(tid) }
                val stop = v?.optString("stop").orEmpty().ifEmpty { Msg.composer_stop }
                if (narrow || counting || p != null) Box(Modifier.size(48.dp).clickable(onClick = stopVoice).testTag("voice.stop"), contentAlignment = Alignment.Center) {
                    Icon(Icons.Default.Stop, Tr.t(stop), tint = dcs.error)
                } else VChip(stop, tag = "voice.stop", press = stopVoice)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun VoiceStrip(tid: String) {
    val said = DataVoice.said?.takeIf { it.first == tid }?.second
    val v = DataVoice.views[tid] ?: if (said != null) JSONObject() else return
    val note = v.optString("note")
    val fixes = v.optJSONArray("fixes").objs(); val ask = v.optJSONObject("ask")
    if (note.isEmpty() && fixes.isEmpty() && ask == null && said == null) return
    Column(Modifier.fillMaxWidth().testTag("voice"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (said != null) Text(said, color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, modifier = Modifier.testTag("voice.said"))
        if (note.isNotEmpty()) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(Tr.t(note), Modifier.weight(1f).testTag("voice.note"), color = if (v.optBoolean("bad")) dcs.error else dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp)
            VChip(Msg.common_close, tag = "voice.close") { DataVoice.act(tid, "voice-err", "") }
        }
        if (fixes.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            fixes.forEachIndexed { i, f -> VChip(f.optString("label"), tag = "voice.fix.$i") { DataVoice.act(tid, f.optString("action"), f.optString("value")) } }
        }
        if (ask != null) {
            val field = ask.optJSONObject("field")
            var typed by remember(ask.optString("text"), field?.optString("value")) { mutableStateOf(field?.optString("value") ?: "") }
            Text(Tr.t(ask.optString("text")), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, modifier = Modifier.testTag("voice.ask"))
            if (ask.optBoolean("fixing") && field != null) DField(typed, { typed = it }, Tr.t(field.optString("hint")).ifEmpty { Msg.android_voice_spelling }, Modifier.testTag("voice.fixfield"))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                ask.optJSONArray("buttons").objs().forEachIndexed { n, b ->
                    val action = b.optString("action")
                    VChip(b.optString("label"), b.optBoolean("primary"), "voice.ask.$n") { DataVoice.act(tid, action, if (action == "voice-fixed") typed else b.optString("value")) }
                }
            }
        }
    }
}

/** Settings, Voice: the hub's rows (label, note, buttons, fields); a press goes to the hub. */
@Composable
internal fun VoiceSettings(highlightRow: String? = null) {
    LaunchedEffect(DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE) DataVoice.loadPage() }
    PageRows(
        "",
        "voice",
        DataVoice.rows,
        DataVoice.pageError,
        autoOpenAdv = highlightRow == "voice-adv",
        highlighted = highlightRow == "dictation",
    ) { action, value, sent ->
        DataVoice.pageAct(action, value, sent)
        // the key and the term are spent once the hub has them
        setOf("secret-save" to "kval", "voice-term" to "vterm", "voice-phrases" to "vphrase").firstOrNull { it.first == action }?.second
    }
}

/**
 * The hub's rows {label, note, tone, buttons:[{label, action, value, on}], fields:[{name, hint, secret, value}]}, drawn the same for every page that has them (Voice, Machines).
 * A row may carry a code to scan: `qr` (one string of '0'/'1' per module row, '1' dark, no quiet zone) and `qrnote`, the line under it.
 * A press calls [act] with the button's action, value and the texts typed; it returns the name of a typed field to clear, if any.
 * The phone's own actions never go to the hub (PageRow.local): `copy` (the value to the clipboard), `share-text` (the share sheet), `open-url` (the browser).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PageRows(
    title: String,
    tag: String,
    rows: List<org.json.JSONObject>,
    error: String,
    autoOpenAdv: Boolean = false,
    highlighted: Boolean = false,
    act: suspend (String, String, Map<String, String>) -> String?,
) {
    val scope = rememberCoroutineScope()
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val typed = remember { mutableStateMapOf<String, String>() }
    val inFlightMap = remember { mutableStateMapOf<Pair<String, String>, String>() }
    val inFlight = remember(inFlightMap) { PageActionPending(inFlightMap) }
    // the row last pressed: a refusal is drawn under it, where the person is looking, not at the top of a long page
    var pressed by remember { mutableStateOf("") }
    val atRow = error.isNotEmpty() && rows.any { it.optString("label") == pressed }
    // rows the hub marks `adv` fold under one Advanced row, closed at first; a refusal under one of them opens it
    val (plain, adv) = SettingsNav.split(rows, SettingsNav.debugAdv)
    var advOpen by androidx.compose.runtime.saveable.rememberSaveable(tag) { mutableStateOf(autoOpenAdv) }
    LaunchedEffect(autoOpenAdv) { if (autoOpenAdv) advOpen = true }
    LaunchedEffect(atRow, pressed) { if (atRow && adv.any { it.optString("label") == pressed }) advOpen = true }
    Column(Modifier.fillMaxWidth().testTag("settings.$tag"), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        if (error.isNotEmpty() && !atRow) DMono(Tr.t(error), dcs.error, 12)
        @Composable fun rowItem(r: JSONObject) {
            val label = r.optString("label")
            PlainRow(
                r, tag,
                { name, hub -> typed[name] ?: hub },
                { name, v -> typed[name] = v },
                error = if (atRow && label == pressed) error else "",
                pendingLabel = { a, v -> inFlight.labelFor(a, v) },
            ) { b ->
                val action = b.optString("action"); val value = b.optString("value"); val sent = r.optJSONArray("fields").objs().associate { field ->
                    val name = field.getString("name")
                    name to (typed[name] ?: field.optString("value"))
                }
                pressed = label
                if (!pageLocal(ctx, action, value) && inFlight.start(action, value)) {
                    scope.launch {
                        try { act(action, value, sent)?.let { typed.remove(it) } }
                        finally { inFlight.finish(action, value) }
                    }
                }
            }
        }
        if (plain.isNotEmpty()) {
            SettingsCard(title.ifEmpty { null }, highlighted = highlighted) {
                plain.forEachIndexed { idx, r ->
                    Box(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = if (r.optBoolean("head")) 8.dp else 11.dp)) {
                        rowItem(r)
                    }
                    if (idx < plain.lastIndex && !r.optBoolean("head") && !plain[idx + 1].optBoolean("head")) {
                        DLine()
                    }
                }
            }
        }
        if (adv.isNotEmpty()) {
            SettingsAdvancedCard(
                title = Msg.mobile_settings_advanced,
                count = adv.size,
                tag = "settings.$tag.adv",
                isOpen = advOpen,
                highlighted = autoOpenAdv,
                onToggle = { advOpen = !advOpen },
            ) {
                adv.forEachIndexed { idx, r ->
                    Box(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = if (r.optBoolean("head")) 8.dp else 11.dp)) {
                        rowItem(r)
                    }
                    if (idx < adv.lastIndex && !r.optBoolean("head") && !adv[idx + 1].optBoolean("head")) {
                        DLine()
                    }
                }
            }
        }
    }
}

/** One of the hub's plain rows {label, note, tone, qr, qrnote, fields, buttons}: each of PageRows' rows, and the MCP page's rows that have no kind.
 *  [shown] is a field's text (the person's, else the hub's value), [type] takes a keystroke; a press hands its button to [press]. [compact]: small chips. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PlainRow(r: JSONObject, tag: String, shown: (String, String) -> String, type: (String, String) -> Unit, compact: Boolean = false, error: String = "", pendingLabel: (String, String) -> String? = { _, _ -> null }, press: (JSONObject) -> Unit) {
    val label = r.optString("label"); val tone = r.optString("tone")
    // a section header (the hub's `head`): its label alone, as the page's own heading is drawn
    if (r.optBoolean("head")) { DMono(Tr.t(label).uppercase(), dfaint, modifier = Modifier.padding(top = 4.dp).testTag("$tag.head.$label")); return }
    // a boolean On/Off hub row (with optional extra action like "Test sound") renders as a sleek native Switch
    val fieldsArr = r.optJSONArray("fields").objs()
    val bs = r.optJSONArray("buttons").objs()
    val qr = PageRow.qr(r)
    val costCard = parseCostCard(r.optJSONObject("costCard"))
    var showFullNote by remember(label, r.optString("note")) { mutableStateOf(false) }

    val rawNote = r.optString("note")
    val fullNote = tag == "machines" && (r.optBoolean("sub") || r.optString("step").isNotEmpty() || tone == "bad")
    val parsedNote = remember(rawNote, fullNote) {
        val text = Tr.lines(rawNote)
        if (fullNote || text.isEmpty()) SettingsCopy.ConciseNote(text, null) else SettingsCopy.concise(text)
    }
    val noteColor = when (tone) { "bad" -> dcs.error; "warn" -> dwarn; "ok" -> dok; else -> dcs.onSurfaceVariant }

    @Composable fun InfoBtn() {
        if (parsedNote.detail != null) {
            Icon(
                if (showFullNote) androidx.compose.material.icons.Icons.Default.ExpandLess else androidx.compose.material.icons.Icons.Default.Info,
                Msg.mobile_plan_details,
                tint = dfaint,
                modifier = Modifier.size(16.dp).clickable { showFullNote = !showFullNote },
            )
        }
    }

    @Composable fun ConciseNoteText() {
        if (parsedNote.summary.isNotEmpty()) {
            Text(
                if (showFullNote) (parsedNote.detail ?: parsedNote.summary) else parsedNote.summary,
                color = noteColor,
                fontFamily = BpUi,
                fontSize = 12.sp,
                lineHeight = 16.sp,
                modifier = Modifier.testTag("$tag.note.$label"),
            )
        }
    }

    if (r.optBoolean("intro") && bs.isEmpty() && fieldsArr.isEmpty()) {
        val txt = Tr.t(label)
        val isMachine = txt.contains(":")
        Column(Modifier.fillMaxWidth().testTag("$tag.row.$label"), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (isMachine) {
                    Text(txt.replace(": ", " · "), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                } else {
                    Text(txt.uppercase(), Modifier.weight(1f), color = dfaint, fontFamily = BpMono, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
                }
                InfoBtn()
            }
            ConciseNoteText()
        }
        return
    }

    if (!compact && fieldsArr.isEmpty() && qr.isEmpty() && costCard == null && bs.size >= 2) {
        val onBtn = bs.firstOrNull { it.optString("label").trim().lowercase() == "on" }
        val offBtn = bs.firstOrNull { it.optString("label").trim().lowercase() == "off" }
        if (onBtn != null && offBtn != null) {
            val extras = bs.filter {
                val l = it.optString("label").trim().lowercase()
                l != "on" && l != "off"
            }
            val largeFont = androidx.compose.ui.platform.LocalDensity.current.fontScale >= 1.45f
            val mod = Modifier.fillMaxWidth().padding(start = if (r.optBoolean("sub")) 22.dp else 0.dp).testTag("$tag.row.$label")
            val switchControl: @Composable () -> Unit = {
                androidx.compose.material3.Switch(
                    checked = onBtn.optBoolean("on"),
                    onCheckedChange = { checked -> press(if (checked) onBtn else offBtn) },
                    modifier = Modifier.testTag("$tag.btn.$label.0"),
                )
            }
            Column(mod, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (largeFont) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(Tr.t(label), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                        InfoBtn()
                    }
                    ConciseNoteText()
                    switchControl()
                } else {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(Tr.t(label), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                InfoBtn()
                            }
                            ConciseNoteText()
                        }
                        switchControl()
                    }
                }
                if (extras.isNotEmpty()) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        extras.forEachIndexed { idx, b ->
                            DBtn(Tr.t(b.optString("label")), b.optBoolean("on"), small = true, modifier = Modifier.testTag("$tag.btn.$label.extra.$idx")) { press(b) }
                        }
                    }
                }
                if (error.isNotEmpty()) Text(Tr.t(error), color = dcs.error, fontFamily = BpMono, fontSize = 12.sp)
            }
            return
        }
    }
    // a checklist row (the hub's `step`): a check when done, an open ring when still to do, before the label
    val step = PageRow.stepMark(r.optString("step"))
    // a row inside the step above it (the hub's `sub`: the sign-in panel under its step): set in to the step's text
    Column(Modifier.fillMaxWidth().padding(start = if (r.optBoolean("sub")) 22.dp else 0.dp).testTag("$tag.row.$label"), verticalArrangement = Arrangement.spacedBy(if (compact) 4.dp else 6.dp)) {
        if (step.isNotEmpty()) Row(verticalAlignment = Alignment.Top) {
            Text(step, color = if (r.optString("step") == "done") dok else dfaint, fontFamily = BpMono, fontSize = 15.sp, modifier = Modifier.testTag("$tag.step.$label"))
            Spacer(Modifier.width(8.dp))
            Text(Tr.t(label), color = if (r.optString("step") == "done") dcs.onSurfaceVariant else dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, lineHeight = 19.sp, fontWeight = FontWeight.Medium)
        }
        // an intro row (the hub's `intro`): what this part of the page is, a size up
        else if (label.isNotEmpty() || !compact) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(if (tag == "machines" && r.optString("machine").isNotEmpty()) label else Tr.t(label), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = if (compact) 14.sp else if (r.optBoolean("intro")) 17.sp else 15.sp, fontWeight = if (r.optBoolean("intro")) FontWeight.SemiBold else FontWeight.Medium)
            if (r.optString("copy").isEmpty()) InfoBtn()
        }
        if (tag == "machines") MachineSetupDetails(r, pendingLabel, press)
        // a note that is a value (a path, an id, a link: the row's `copy`) has its copy button beside it
        val noteCopy = r.optString("copy")
        if (r.optString("note").isNotEmpty()) {
            if (noteCopy.isNotEmpty()) Row(verticalAlignment = Alignment.CenterVertically) {
                Text(Tr.lines(r.optString("note")), color = when (tone) { "bad" -> dcs.error; "warn" -> dwarn; "ok" -> dok; else -> dcs.onSurfaceVariant }, fontFamily = BpMono, fontSize = 11.sp,
                    lineHeight = 15.sp, modifier = Modifier.weight(1f, fill = false).testTag("$tag.note.$label"))
                Spacer(Modifier.width(4.dp)); CopyButton(noteCopy, tag = "$tag.copy.$label", size = 14)
            } else {
                ConciseNoteText()
            }
        }
        // the price before the press (the row's `costCard`: the Cloud VM's): two quiet lines, what it is and costs, then who bills; no button of its own
        parseCostCard(r.optJSONObject("costCard"))?.lines()?.let { (price, billed) ->
            Column(Modifier.fillMaxWidth().clip(dShape).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).padding(horizontal = 10.dp, vertical = 8.dp).testTag("$tag.cost.$label"), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(price, color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, lineHeight = 18.sp, modifier = Modifier.testTag("$tag.cost.price.$label"))
                if (billed != null) Text(billed, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, lineHeight = 16.sp, modifier = Modifier.testTag("$tag.cost.billed.$label"))
            }
        }
        // a code to scan (a pairing link's), as the hub drew it, and its line (the code, the address, until when)
        val qr = PageRow.qr(r)
        if (qr.isNotEmpty()) QrCode(qr, Modifier.fillMaxWidth().testTag("$tag.qr.$label"))
        if (r.optString("qrnote").isNotEmpty()) Text(Tr.t(r.optString("qrnote")), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, modifier = Modifier.testTag("$tag.qrnote.$label"))
        r.optJSONArray("fields").objs().forEach { f ->
            val name = f.optString("name")
            val v = shown(name, f.optString("value"))
            val lines = f.optInt("lines", 1).coerceIn(1, 12)
            Box(Modifier.fillMaxWidth().clip(dShape).background(dview).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).padding(horizontal = 10.dp, vertical = if (compact) 9.dp else 10.dp).testTag("$tag.field.$name")) {
                if (v.isEmpty()) Text(Tr.t(f.optString("hint")), color = dfaint, fontFamily = BpMono, fontSize = 13.sp, maxLines = 1)
                BasicTextField(v, { type(name, it) }, textStyle = TextStyle(color = dcs.onSurface, fontFamily = BpMono, fontSize = 13.sp), cursorBrush = SolidColor(dcs.primary), singleLine = lines == 1, minLines = lines,
                    visualTransformation = if (f.optBoolean("secret")) PasswordVisualTransformation() else VisualTransformation.None, modifier = Modifier.fillMaxWidth())
            }
        }
        val bs = r.optJSONArray("buttons").objs()
        if (bs.isNotEmpty()) FlowRow(Modifier.padding(top = if (compact) 4.dp else 0.dp), horizontalArrangement = Arrangement.spacedBy(if (compact) 4.dp else 6.dp), verticalArrangement = Arrangement.spacedBy(if (compact) 4.dp else 6.dp)) {
            bs.forEachIndexed { i, b ->
                if (tag == "machines" && r.optString("deviceCode").isNotEmpty() && b.optString("value") == r.optString("deviceCode") && b.optString("action") in setOf("copy", "copy-text")) return@forEachIndexed
                // a Copy press (Copy link, Copy code): the copy primitive, its check in place
                if (b.optString("action") == "copy" || b.optString("action") == "copy-text") CopyChip(Tr.t(b.optString("label")), b.optString("value"), Modifier.testTag("$tag.btn.$label.$i"), compact)
                else if (compact) {
                    val pending = pendingLabel(b.optString("action"), b.optString("value"))
                    if (pending != null) DBtn(Tr.t(pending), b.optBoolean("on"), enabled = false, small = true, busy = true, modifier = Modifier.testTag("$tag.btn.$label.$i")) {}
                    else McpChip(Tr.t(b.optString("label")), b.optBoolean("on"), Modifier.testTag("$tag.btn.$label.$i")) { press(b) }
                } else {
                    val pending = pendingLabel(b.optString("action"), b.optString("value"))
                    DBtn(Tr.t(pending ?: b.optString("label")), b.optBoolean("on") && !(r.optString("provider") == "claude" && r.optString("scope") == "machine"), enabled = pending == null, busy = pending != null, modifier = Modifier.testTag("$tag.btn.$label.$i")) { press(b) }
                }
            }
        }
        if (error.isNotEmpty()) Text(Tr.t(error), color = dcs.error, fontFamily = BpMono, fontSize = 12.sp, modifier = Modifier.testTag("$tag.error.$label"))
    }
}

/** What a page row says that is the phone's own business. Pure: DevicesPageTest. */
object PageRow {
    /** The row's code: its rows when they draw a square of '0'/'1' (anything else draws nothing, never half a code). */
    fun qr(r: JSONObject): List<String> {
        val a = r.optJSONArray("qr") ?: return emptyList()
        val rows = (0 until a.length()).map { a.opt(it) as? String ?: return emptyList() }
        if (rows.isEmpty() || rows.any { it.length != rows.size || it.any { c -> c != '0' && c != '1' } }) return emptyList()
        return rows
    }
    /** Whether these rows hold a button for [action] (the Machines page's `machine-home`: the move back is offered there already). */
    fun offers(rows: List<JSONObject>, action: String): Boolean = rows.any { r -> r.optJSONArray("buttons")?.let { b -> (0 until b.length()).any { b.optJSONObject(it)?.optString("action") == action } } == true }
    /** A checklist row's mark (the hub's `step`): a check when done, an open ring when to do, nothing for any other row. */
    fun stepMark(step: String): String = when (step) { "done" -> "\u2713"; "todo" -> "\u25CB"; else -> "" }
    /** Done on the phone, never sent: copy (and the older copy-text), share-text, open-url (http and https only). */
    fun local(action: String): Boolean = action in setOf("copy", "copy-text", "share-text", "open-url")
    fun webUrl(value: String): Boolean { val v = value.trim().lowercase(); return (v.startsWith("https://") || v.startsWith("http://")) && v.length > v.indexOf("://") + 3 }
}

/** A press the phone does itself (PageRow.local): true when it was one, whether or not it could be done. */
internal fun pageLocal(ctx: android.content.Context, action: String, value: String): Boolean {
    if (!PageRow.local(action)) return false
    when (action) {
        "copy", "copy-text" -> {
            (ctx.getSystemService(android.content.Context.CLIPBOARD_SERVICE) as android.content.ClipboardManager).setPrimaryClip(android.content.ClipData.newPlainText("Backplane", value))
            DataClient.say(Msg.android_copied)
        }
        "share-text" -> runCatching {
            ctx.startActivity(android.content.Intent.createChooser(android.content.Intent(android.content.Intent.ACTION_SEND).setType("text/plain").putExtra(android.content.Intent.EXTRA_TEXT, value), null)
                .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
        }
        "open-url" -> if (PageRow.webUrl(value)) runCatching {
            ctx.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(value.trim())).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
        }.onFailure { DataClient.say(Msg.android_link_noapp) }
    }
    return true
}
