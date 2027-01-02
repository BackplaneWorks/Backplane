package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// The conversation's own chrome: one line under the title, one line over the composer, and a composer of one row (the iOS redesign's shape).

/** What the line over the composer says: what was refused first, then what waits, then what runs. Null: nothing to say, no line. */
internal data class TrayLine(val kind: Kind, val queued: Int, val live: Int, val text: String) {
    enum class Kind { REFUSED, QUEUED, WORK }
    companion object {
        fun of(queue: List<QRow>, work: DWork?): TrayLine? {
            val live = work?.live ?: 0
            val failed = queue.filter { it.delivery?.failed == true }
            return when {
                failed.isNotEmpty() -> TrayLine(Kind.REFUSED, failed.size, live, failed.first().shownText())
                queue.isNotEmpty() -> TrayLine(Kind.QUEUED, queue.size, live, queue.first().shownText())
                // finished rows stay in the menu and the sheet: they are no reason to take a line from the chat
                live > 0 -> TrayLine(Kind.WORK, 0, live, work!!.rows.firstOrNull { it.act.isNotEmpty() }?.title ?: work.rows.firstOrNull()?.title.orEmpty())
                else -> null
            }
        }
    }
}

/** The model's own name from the hub's chip ("claude / opus / high"), for the composer's hint; "" when it names none. */
internal fun chipModelName(chip: String, model: String): String {
    val named = chip.split(" / ").getOrNull(1)?.substringBefore(" · ")?.trim().orEmpty().ifEmpty { model.trim() }
    return if (named == "default" || named == "auto") "" else named
}

/** After the project, on the title's second line: the state, the plan, the machine, and the line to the hub when it is down. */
@Composable
internal fun RowScope.ThreadHeadStatus(t: DThread, plan: String, planTint: Color, hub: () -> Unit) {
    val offline = DataClient.conn == DataClient.Conn.OFFLINE && DataClient.restartText == null
    val connecting = DataClient.conn == DataClient.Conn.CONNECTING && DataClient.restartText == null
    @Composable fun word(s: String, c: Color, m: Modifier = Modifier, bold: Boolean = false) =
        Text(streamed(s), m, color = c, fontFamily = BpUi, fontSize = 12.sp, lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = if (bold) FontWeight.SemiBold else FontWeight.Normal)
    Spacer(Modifier.width(6.dp))
    if (offline || connecting) {
        Row(Modifier.testTag(if (connecting) "conn.reconnecting" else "conn.strip"), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(6.dp).clip(CircleShape).background(if (connecting) Kit.warn else Kit.bad)); Spacer(Modifier.width(5.dp))
            word(if (connecting) Msg.mobile_conn_reconnecting else Msg.android_offline_word, if (connecting) Kit.warn else Kit.bad)
            if (offline) word(Msg.android_hub, Kit.accent, Modifier.testTag("conn.hub").clickable(onClick = hub).padding(horizontal = 8.dp), bold = true)
        }
        return
    }
    StatusDot(t, 7); Spacer(Modifier.width(5.dp))
    word(statusLabel(dStatusWord(t)), Kit.dim, Modifier.testTag("thread.state"))
    if (plan.isNotEmpty()) word(" · $plan", planTint, Modifier.testTag("thread.planmode"), bold = true)
    t.mark?.let { m -> word(" · " + m.name + if (m.away) " · " + Msg.android_away else "", Kit.dim, Modifier.testTag("thread.machine").weight(1f, fill = false)) }
}

/** The line over the composer; a tap opens the queue and the background work. A message that can go now keeps its Steer here, one tap as before. */
@Composable
internal fun TrayLineRow(tid: String, line: TrayLine, queue: List<QRow>, open: () -> Unit) {
    val tint = when (line.kind) { TrayLine.Kind.REFUSED -> Kit.bad; TrayLine.Kind.QUEUED -> Kit.dim; TrayLine.Kind.WORK -> Kit.ok }
    val head = when (line.kind) {
        TrayLine.Kind.REFUSED -> Msg.conversation_line_refused(line.queued)
        TrayLine.Kind.QUEUED -> Msg.conversation_line_queued(line.queued)
        TrayLine.Kind.WORK -> ""
    }
    Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).clickable(onClickLabel = Msg.conversation_line_hint, role = Role.Button, onClick = open).padding(start = 18.dp, end = 10.dp).testTag("thread.tray"),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(when (line.kind) { TrayLine.Kind.REFUSED -> Icons.Default.ErrorOutline; TrayLine.Kind.QUEUED -> Icons.Default.Schedule; TrayLine.Kind.WORK -> Icons.Default.Layers }, null, tint = tint, modifier = Modifier.size(16.dp))
        if (line.live > 0) Text("${line.live}", color = Kit.ok, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        if (head.isNotEmpty()) Text(head, color = tint, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
        Text(streamed(line.text), Modifier.weight(1f), color = Kit.text, fontFamily = BpUi, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        val first = queue.firstOrNull()
        first?.buttons?.firstOrNull { it.action == "q-steer" }?.let { b ->
            TextButton({ DataClient.queuePress(tid, b) }, Modifier.testTag("tray.q-steer"), contentPadding = PaddingValues(horizontal = 10.dp)) { Text(first.buttonLabel(b), fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1) }
        } ?: Icon(Icons.Default.ExpandLess, null, tint = Kit.dim, modifier = Modifier.size(18.dp))
    }
}

/** What the line opens: the queue with every button the hub gives it, and the background work. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TraySheet(close: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    ModalBottomSheet(onDismissRequest = close, shape = dShapeSheet, containerColor = Kit.ground, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().heightIn(max = 560.dp).verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 12.dp).testTag("thread.tray.sheet")) {
            Text(Msg.conversation_tray_open, Modifier.padding(horizontal = 16.dp, vertical = 8.dp), color = Kit.text, fontFamily = BpUi, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
            content()
        }
    }
}

/** The background work in the sheet: each job with what it does now, and its one button. A subagent opens its own view. */
@Composable
internal fun TrayWork(tid: String, w: DWork) {
    val openSub = LocalOpenSub.current
    Column(Modifier.testTag("thread.work")) {
        KitHead(Msg.android_work_head(Tr.t(w.word)))
        w.rows.forEachIndexed { i, r ->
            val sub = r.key.isNotEmpty() && DataClient.has("subview")
            KitCardPart(i == 0, i == w.rows.lastIndex) {
                Row(Modifier.fillMaxWidth().clickable(enabled = sub) { openSub(r.key) }.heightIn(min = 56.dp).padding(start = Kit.gutter, end = Kit.small, top = Kit.small, bottom = Kit.small).testTag(if (sub) "thread.work.sub.${r.key}" else "thread.work.row"),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(Kit.small)) {
                    Column(Modifier.weight(1f)) {
                        Text(streamed(r.title), color = Kit.text, fontFamily = BpUi, fontSize = 15.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        listOf(Tr.t(r.doing.ifEmpty { "${r.kind} · ${r.state}" }), Tr.t(r.meta)).filter { it.isNotEmpty() }.forEach {
                            Text(streamed(it), color = Kit.dim, fontFamily = BpUi, fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    if (r.label.isNotEmpty()) KitButton(Tr.t(r.label), if (r.act == "open-thread") KitKey.Quiet else KitKey.Plain, Modifier.testTag("thread.work.${r.act}.${r.value}")) {
                        if (r.act == "open-thread") DataClient.openLink("backplane://thread/${r.value}", tid) else DataClient.workAct(tid, r)
                    }
                    if (sub) Icon(Icons.Default.ChevronRight, Msg.android_open, tint = Kit.dim, modifier = Modifier.size(20.dp))
                }
            }
        }
    }
}

/** The composer's box: one rounded surface around every control, lit while it has the keyboard. */
@Composable
internal fun ComposerShell(line: Color, focused: Boolean, content: @Composable RowScope.() -> Unit) {
    val shape = RoundedCornerShape(26.dp)
    val edge = if (line != Color.Unspecified) line else if (focused) Kit.accent.copy(alpha = .55f) else Kit.line
    Row(Modifier.fillMaxWidth().clip(shape).background(Kit.card).border(BorderStroke(1.dp, edge), shape).padding(horizontal = 2.dp), verticalAlignment = Alignment.Bottom, content = content)
}

/** A round control in the composer: 48 dp to touch, smaller to see. */
@Composable
internal fun ComposerDot(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, tag: String, fill: Color = Color.Transparent, tint: Color = Kit.dim, enabled: Boolean = true, press: () -> Unit) {
    Box(Modifier.size(48.dp).clip(CircleShape).clickable(enabled = enabled, role = Role.Button, onClick = press).testTag(tag), contentAlignment = Alignment.Center) {
        Box(Modifier.size(36.dp).clip(CircleShape).background(fill), contentAlignment = Alignment.Center) { Icon(icon, label, tint = tint, modifier = Modifier.size(20.dp)) }
    }
}

/** The model in the composer: its maker's mark, with the context around it as a ring. A tap opens the picker, held it shows the favorites. */
@Composable
internal fun ModelRing(t: DThread, favorites: FavoriteMenuState, open: () -> Unit) {
    val pct = t.ctxPct.takeIf { it >= 0 }?.coerceAtMost(100)
    val tone = if (pct == null) Color.Transparent else if (pct >= 85) Kit.bad else if (pct >= 60 || t.memory?.state == "held") Kit.warn else Kit.dim
    val track = if (pct == null) Color.Transparent else Kit.line
    val name = streamed(t.chip.ifEmpty { "${t.provider} / ${t.model.ifEmpty { Msg.common_default }}" })
    val said = pct?.let { Msg.conversation_line_context(it) }.orEmpty()
    Box(Modifier.size(48.dp).favoritePress(favorites).clip(CircleShape).clickable(role = Role.Button, onClick = open)
        .semantics { contentDescription = name; if (said.isNotEmpty()) stateDescription = said }.testTag("thread.model"), contentAlignment = Alignment.Center) {
        FavoriteMenu(favorites)
        Box(Modifier.size(32.dp).drawBehind {
            val w = 2.dp.toPx(); val at = Offset(w / 2, w / 2); val box = Size(size.width - w, size.height - w)
            drawArc(track, 0f, 360f, false, at, box, style = Stroke(w))
            if (pct != null) drawArc(tone, -90f, 3.6f * pct, false, at, box, style = Stroke(w, cap = StrokeCap.Round))
        }, contentAlignment = Alignment.Center) {
            val maker = t.provider.ifEmpty { ProviderMarks.providerOfChip(t.chip) }
            if (maker.isNotEmpty()) ProviderMark(maker, 17.dp) else Icon(Icons.Default.AutoAwesome, null, tint = Kit.dim, modifier = Modifier.size(17.dp))
        }
    }
}

/** Everything a message can take with it, and how it is worked on, behind one plus. */
@Composable
internal fun ComposerPlus(photos: PhotoToolsState, file: () -> Unit, plan: DPlanMode?, setPlan: (PlanModeTarget) -> Unit, tray: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    fun pictures(run: () -> Unit) { open = false; if (DataClient.canSendImages) run() else photos.say(Msg.android_pictures_old) }
    @Composable fun item(label: String, icon: androidx.compose.ui.graphics.vector.ImageVector, tag: String, on: Boolean = false, run: () -> Unit) =
        DropdownMenuItem({ Text(label, fontFamily = BpUi) }, run, Modifier.testTag(tag), leadingIcon = { Icon(icon, null) }, trailingIcon = if (on) ({ Icon(Icons.Default.Check, null, tint = Kit.accent) }) else null)
    Box {
        ComposerDot(Icons.Default.Add, Msg.composer_attach, "thread.attach") { open = true }
        DropdownMenu(open, { open = false }) {
            item(Msg.android_photo_choose, Icons.Default.Image, "thread.attach.pick") { pictures(photos.onPick) }
            item(Msg.android_photo_take, Icons.Default.PhotoCamera, "thread.attach.camera") { pictures(photos.onCamera) }
            item(Msg.native_attach_paste, Icons.Default.ContentPaste, "thread.attach.paste") { pictures(photos.onPaste) }
            item(Msg.draw_title, Icons.Default.Draw, "thread.draw") { pictures(photos.onDraw) }
            item(Msg.android_attach_file, Icons.Default.Description, "thread.attach.file") { open = false; file() }
            if (plan != null) {
                HorizontalDivider(color = Kit.line)
                val scope = if (plan.isActive) plan.scope else "off"
                DropdownMenuItem({ Text(Msg.gpui_mgmt_plan_tab, fontFamily = BpUi, color = Kit.dim, fontSize = 13.sp) }, {}, enabled = false, leadingIcon = { Icon(Icons.Default.Checklist, null) })
                item(Msg.settings_lang_off, Icons.Default.Block, "thread.plan.off", !plan.isActive) { open = false; setPlan(PlanModeTarget.OFF) }
                item(Msg.gpui_planmode_scope_once, Icons.Default.LooksOne, "thread.plan.once", scope == "once") { open = false; setPlan(PlanModeTarget.ONCE) }
                item(Msg.gpui_planmode_scope_always, Icons.Default.Repeat, "thread.plan.always", scope == "always") { open = false; setPlan(PlanModeTarget.ALWAYS) }
            }
            HorizontalDivider(color = Kit.line)
            item(Msg.conversation_tray_open, Icons.Default.Layers, "thread.tray.open") { open = false; tray() }
        }
    }
}
