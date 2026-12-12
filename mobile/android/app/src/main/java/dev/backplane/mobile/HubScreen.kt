package dev.backplane.mobile

import androidx.compose.ui.draw.clip
import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Star
import androidx.compose.foundation.border
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// The Hub screen (docs/PHONE-DATA.md): native, on plain HTTP, reachable with the socket down. What it shows is HubRescue's; the buttons are the hub's. The same as iOS's HubView.swift.
@Composable
internal fun HubScreen(back: () -> Unit) {
    val scope = rememberCoroutineScope()
    val http = remember(DataClient.link) { DataClient.hubHttp() }
    var fetch by remember { mutableStateOf<HubFetch>(HubFetch.Loading) }
    var asking by remember { mutableStateOf<HubAction?>(null) }
    var sending by remember { mutableStateOf(false) }
    var answer by remember { mutableStateOf("") }
    var progress by remember { mutableStateOf("") }
    var waitFrom by remember { mutableStateOf<Long?>(null) }
    var moved by remember { mutableStateOf(false) }
    val busy = sending || waitFrom != null

    suspend fun load() {
        val f = http?.status() ?: HubFetch.Unreachable
        fetch = f
        (f as? HubFetch.Got)?.status?.notice?.let(DataClient::heardNotice)
    }
    fun send(a: HubAction) {
        asking = null; sending = true; answer = ""; progress = ""
        scope.launch {
            val after = HubRescue.after(http?.control(a.id) ?: HubReply.Unreachable)
            answer = after.text; sending = false
            if (after.poll) { moved = false; waitFrom = SystemClock.elapsedRealtime() }
        }
    }
    LaunchedEffect(Unit) { load() }
    // ends with the screen, pauses with the app; the three minutes keep counting from the send
    LaunchedEffect(waitFrom, DataClient.foreground) {
        val from = waitFrom ?: return@LaunchedEffect
        if (!DataClient.foreground) return@LaunchedEffect
        while (true) {
            delay(HubRescue.POLL_MS)
            val s = HubRescue.step(http?.health(), SystemClock.elapsedRealtime() - from, moved)
            moved = s.moved; progress = s.text
            if (s.done) { load(); waitFrom = null; return@LaunchedEffect }
        }
    }

    asking?.let { a ->
        AlertDialog(onDismissRequest = { asking = null }, shape = dShapeDialog,
            title = { Text(Tr.t(a.label) + if (Tr.lang == "ja") "？" else "?", fontFamily = BpUi, fontSize = 16.sp, fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold) },
            text = if (a.text.isEmpty()) null else { { Text(Tr.t(a.text), fontFamily = BpUi, fontSize = 14.sp) } },
            confirmButton = { DBtn(Tr.t(a.label), true, modifier = Modifier.testTag("hub.confirm")) { send(a) } },
            dismissButton = { DBtn(Msg.common_cancel, false, modifier = Modifier.testTag("hub.cancel")) { asking = null } })
    }
    val panel = HubRescue.panel(fetch)
    Column(Modifier.fillMaxSize()) {
        DBar(Msg.android_hub, back)
        Column(Modifier.padding(16.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            DMono(DataClient.hubAddr, dcs.onSurfaceVariant, 12)   // where the hub is reached: these requests go to its address
            Text(Tr.t(panel.text), Modifier.testTag("hub.text"), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp)
            panel.actions.forEach { a -> DBtn(Tr.t(a.label), false, !busy, Modifier.fillMaxWidth().testTag("hub.action.${a.id}")) { asking = a } }
            if (answer.isNotEmpty()) Text(Tr.t(answer), Modifier.testTag("hub.answer"), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp)
            if (progress.isNotEmpty()) Text(Tr.t(progress), Modifier.testTag("hub.progress"), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp)
            if (fetch != HubFetch.Loading) DBtn(Msg.common_refresh, false, !busy, Modifier.testTag("hub.refresh")) { fetch = HubFetch.Loading; scope.launch { load() } }
            panel.incidents.forEach { i ->
                DLine()
                DMono(dStamp(i.atMs), dfaint)
                Text(listOf(i.what, i.why, i.did).filter { it.isNotEmpty() }.joinToString(" · ") { Tr.t(it) }, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp)
            }
        }
    }
}

/** The hub's own word that something is off (hello `notice`), one line; a tap opens the Hub screen. */
@Composable
internal fun HubBanner(open: () -> Unit) {
    val n = DataClient.notice
    if (n.text.isEmpty()) return
    Column(Modifier.testTag("hub.banner").clickable(onClick = open)) {
        Row(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            DDot(if (n.warn) dwarn else dfaint, 8); Spacer(Modifier.width(8.dp))
            Text(Tr.t(n.text), color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        DLine()
    }
}

/** Alerts, asked for once the person sees why (Android 13+): one line, Allow alerts shows the system's question, Not now hides it for a week (AppSettings.alertsLaterAt, alertsDue).
 *  Shown once paired and online, so it sits over Bub's chat or the list, never over the pairing screen. */
@Composable
internal fun AlertsBanner() {
    val act = LocalContext.current as? android.app.Activity ?: return
    if (!DataClient.alertsAsk || DataClient.conn != DataClient.Conn.ONLINE) return
    Column(Modifier.testTag("alerts.banner")) {
        Row(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(Msg.android_alerts_ask, Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.width(8.dp))
            // a filled primary button, as iOS's DButton(primary: true)
            DBtn(Msg.android_alerts_allow, true, true, Modifier.testTag("alerts.allow")) {
                DataClient.alertsAsk = false
                if (android.os.Build.VERSION.SDK_INT >= 33) act.requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 1)
            }
            Spacer(Modifier.width(4.dp))
            DText(Msg.android_alerts_later, dcs.onSurfaceVariant, 13, Modifier.testTag("alerts.later").clickable { DataClient.alertsAsk = false; AppSettings.putAlertsLater(System.currentTimeMillis()) }.padding(horizontal = 4.dp, vertical = 4.dp), lines = 1)
        }
        DLine()
    }
}

/** The one-time telemetry notice (DataClient.telemetryNotice), one line: Turn off turns telemetry off, Settings opens the app's Settings, ✕ closes it.
 *  Shown sends "shown" once it is drawn (DataClient.telemetryShown). */
@Composable
internal fun TelemetryBanner(settings: () -> Unit) {
    val n = DataClient.telemetryNotice ?: return
    Column(Modifier.testTag("telemetry.banner")) {
        Row(Modifier.fillMaxWidth().background(dcs.surfaceContainerHigh).padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            val hub = DataClient.usingKey
            val revision = DataClient.noticeRevision
            // Replace the click targets too. A press begun on an older offer must end there.
            key(hub, n, revision) {
                val text = remember { TelemetryText() }
                val check = rememberNoticeDraw(text, hub, n, revision)
                Text(Tr.t(n.text), Modifier.weight(1f).observeNotice(text, check), color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp,
                    lineHeight = 18.sp, maxLines = 3, overflow = TextOverflow.Ellipsis, onTextLayout = text::measured)
                Spacer(Modifier.width(8.dp))
                DText(Tr.t(n.off.ifEmpty { "Turn off" }), dcs.primary, 13, Modifier.testTag("telemetry.off").noticeClick(check) { DataClient.telemetryAct("off") }.padding(horizontal = 4.dp, vertical = 4.dp), bold = true, lines = 1)
                DText(Tr.t(n.settings.ifEmpty { "Settings" }), dcs.onSurfaceVariant, 13, Modifier.testTag("telemetry.settings").noticeClick(check, onClick = settings).padding(horizontal = 4.dp, vertical = 4.dp), lines = 1)
                Box(Modifier.size(28.dp).noticeClick(check, close = true) { DataClient.telemetryAct("close") }.testTag("telemetry.close"), contentAlignment = Alignment.Center) { Icon(Icons.Default.Close, Msg.common_close, tint = dcs.onSurfaceVariant, modifier = Modifier.size(16.dp)) }
            }
        }
        DLine()
    }
}

/** The GitHub star suggestion (DataClient.star): a compact card under the top bar, the hub's title on one line, then actions that wrap when needed: Star on
 *  GitHub (opens the page, decides open), Later (a week, decides later) and a dim Don't ask again (decides dismiss). It waits for a pause (DStarOffer.due). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun StarBanner() {
    val s = DataClient.star ?: return
    if (!DStarOffer.due(s, DataClient.threads.any { it.state == "working" || it.state == "asking" }, DataClient.typing())) return
    val ctx = LocalContext.current
    // Keep the actions clear of the list's expanded touch bounds (up to 24 dp above its viewport).
    Column(
        Modifier.fillMaxWidth().padding(start = 8.dp, top = 8.dp, end = 8.dp, bottom = 12.dp)
            .clip(dShapeCard).background(dcs.surfaceContainerHigh).border(androidx.compose.foundation.BorderStroke(1.dp, dcs.primary), dShapeCard)
            .padding(start = 12.dp, top = 8.dp, end = 12.dp, bottom = 12.dp).testTag("star.banner"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.Star, null, tint = dcs.primary, modifier = Modifier.size(16.dp)); Spacer(Modifier.width(8.dp))
            Text(Tr.t(s.text), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        val action = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)
        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            DBtn(Tr.t(s.label.ifEmpty { "Star on GitHub" }), true, small = true, modifier = action.testTag("star.open")) {
                runCatching { ctx.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(s.url)).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)) }
                DataClient.starDecide("open")
            }
            DBtn(Tr.t("Later"), false, small = true, modifier = Modifier.padding(horizontal = 6.dp).then(action).testTag("star.later")) { DataClient.starDecide("later") }
            DText(Tr.t("Don't ask again"), dcs.onSurfaceVariant, 12,
                action.clip(dShape).clickable { DataClient.starDecide("dismiss") }.wrapContentSize().padding(horizontal = 6.dp).testTag("star.dismiss"), lines = 1)
        }
    }
}
