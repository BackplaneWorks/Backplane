package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/**
 * Executive Focus & Chief-of-Staff screen for Android (opt-in Uberbot extension; hidden when OFF).
 * Driven 100% by hub `focus.*` RPCs — zero hardcoded UI data.
 */
@Composable
internal fun FocusScreen(back: () -> Unit) {
    val scope = rememberCoroutineScope()
    val dcs = MaterialTheme.colorScheme
    var snap by remember { mutableStateOf<JSONObject?>(null) }
    var briefTab by remember { mutableStateOf("morning") }
    var errorText by remember { mutableStateOf<String?>(null) }

    fun callFocus(method: String, params: JSONObject = JSONObject()) {
        scope.launch {
            try {
                val reply = DataClient.call(method, params)
                snap = reply.optJSONObject("result") ?: reply
                errorText = null
            } catch (e: Throwable) {
                errorText = e.message ?: ""
            }
        }
    }

    LaunchedEffect(Unit) { callFocus("focus.get") }

    val cardShape = RoundedCornerShape(14.dp)
    val innerShape = RoundedCornerShape(10.dp)
    val soloOn = snap?.optBoolean("soloCalendar", false) == true
    val pillars = snap?.optJSONArray("pillars") ?: JSONArray()
    val decisions = snap?.optJSONArray("decisions") ?: JSONArray()
    val radar = snap?.optJSONArray("radar") ?: JSONArray()
    val morning = snap?.optJSONObject("morningBrief")
    val eod = snap?.optJSONObject("eodSweep")

    Column(Modifier.fillMaxSize().background(dcs.background)) {
        DBar(
            title = Tr.t("Executive Focus"),
            back = back,
            trailing = {
                IconButton(onClick = { callFocus("focus.get") }) {
                    Icon(Icons.Default.Refresh, contentDescription = Tr.t("Refresh"))
                }
            },
        )
        Column(
            Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            if (!errorText.isNullOrEmpty()) {
                Text(errorText!!, color = dcs.error, style = MaterialTheme.typography.bodySmall)
            }

            // Guardrail strip + quick brief triggers
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    if (soloOn) Tr.t("Chief of Staff · Guardrails: emails & external invites staged · solo blocks on")
                    else Tr.t("Chief of Staff · Guardrails: emails & external invites staged"),
                    style = MaterialTheme.typography.labelSmall,
                    color = dcs.onSurfaceVariant,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = {
                        briefTab = "morning"
                        callFocus("focus.brief.generate", JSONObject().put("kind", "morning"))
                    }) { Text(Tr.t("Morning Brief")) }
                    OutlinedButton(onClick = {
                        briefTab = "eod"
                        callFocus("focus.brief.generate", JSONObject().put("kind", "eod"))
                    }) { Text(Tr.t("EOD Sweep")) }
                }
            }

            // Morning Brief / End-of-Day Sweep & Overnight Handoff card
            Column(
                Modifier
                    .fillMaxWidth()
                    .clip(cardShape)
                    .background(dcs.surface)
                    .border(BorderStroke(1.dp, dcs.outlineVariant), cardShape)
                    .padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(selected = briefTab == "morning", onClick = { briefTab = "morning" }, label = { Text(Tr.t("Morning Brief")) })
                    FilterChip(selected = briefTab == "eod", onClick = { briefTab = "eod" }, label = { Text(Tr.t("EOD Sweep")) })
                }
                if (briefTab == "morning") {
                    if (morning == null) {
                        Text(Tr.t("No Morning Brief yet today. Tap Morning Brief to synthesize one."), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
                    } else {
                        Text(morning.optString("summary"), style = MaterialTheme.typography.bodyMedium)
                        val movers = morning.optJSONArray("topMovers") ?: JSONArray()
                        for (i in 0 until movers.length()) {
                            val m = movers.optJSONObject(i) ?: continue
                            Column(
                                Modifier
                                    .fillMaxWidth()
                                    .clip(innerShape)
                                    .background(dcs.background)
                                    .padding(10.dp),
                            ) {
                                Text("0${i + 1} · ${m.optString("kind")}", style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                                Text(m.optString("title"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                            }
                        }
                    }
                } else {
                    if (eod == null) {
                        Text(Tr.t("No End-of-Day Sweep yet today. Tap EOD Sweep to summarize shipped work."), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
                    } else {
                        val briefId = eod.optString("id")
                        Text(eod.optString("summary"), style = MaterialTheme.typography.bodyMedium)
                        val props = eod.optJSONArray("overnightProposals") ?: JSONArray()
                        for (i in 0 until props.length()) {
                            val pr = props.optJSONObject(i) ?: continue
                            val pid = pr.optString("id")
                            val launched = pr.optString("launchedThreadId")
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .clip(innerShape)
                                    .background(dcs.background)
                                    .padding(10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Column(Modifier.weight(1f).padding(end = 8.dp)) {
                                    Text(pr.optString("title"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                                    Text(pr.optString("prompt"), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant, maxLines = 2)
                                }
                                if (launched.isNotEmpty()) {
                                    Text(Tr.t("Running overnight"), style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                                } else {
                                    Button(onClick = {
                                        callFocus("focus.overnight.launch", JSONObject().put("briefId", briefId).put("proposalId", pid))
                                    }) { Text(Tr.t("Run overnight")) }
                                }
                            }
                        }
                    }
                }
            }

            // Zone 1: North Star / Focus Pillars
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(Tr.t("NORTH STAR · FOCUS PILLARS"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                Text("${pillars.length()}/5", style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
            }
            if (pillars.length() == 0) {
                Text(Tr.t("Ask your Uberbot to set your 3–5 Focus Pillars."), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
            } else {
                for (i in 0 until pillars.length()) {
                    val p = pillars.optJSONObject(i) ?: continue
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .clip(cardShape)
                            .background(dcs.surface)
                            .border(BorderStroke(1.dp, dcs.outlineVariant), cardShape)
                            .padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text("0${i + 1}", style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                        Text(p.optString("title"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                        Text(p.optString("detail"), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
                    }
                }
            }

            // Zone 2: Decisions Waiting on You
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(Tr.t("DECISIONS WAITING ON YOU"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                Text("${decisions.length()}", style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
            }
            if (decisions.length() == 0) {
                Text(Tr.t("Clear queue. No decisions waiting on your sign-off."), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
            } else {
                for (i in 0 until decisions.length()) {
                    val d = decisions.optJSONObject(i) ?: continue
                    val did = d.optString("id")
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .clip(cardShape)
                            .background(dcs.surface)
                            .border(BorderStroke(1.dp, dcs.outlineVariant), cardShape)
                            .padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(d.optString("kindLabel"), style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                            Text(d.optString("dueLabel"), style = MaterialTheme.typography.labelSmall, color = dcs.error)
                        }
                        Text(d.optString("title"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                        Text(d.optString("context"), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
                        Text(d.optString("guardrailNote"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Button(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "approve")) }) { Text(Tr.t("Approve")) }
                            OutlinedButton(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "delegate")) }) { Text(Tr.t("Delegate")) }
                            OutlinedButton(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "snooze")) }) { Text(Tr.t("Snooze")) }
                            TextButton(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "drop")) }) { Text(Tr.t("Drop")) }
                        }
                    }
                }
            }

            // Zone 3: Drifting & Pending Radar
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(Tr.t("DRIFTING & PENDING RADAR"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                Text("${radar.length()}", style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
            }
            if (radar.length() == 0) {
                Text(Tr.t("Nothing drifting. Commitments and active projects are on track."), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
            } else {
                for (i in 0 until radar.length()) {
                    val r = radar.optJSONObject(i) ?: continue
                    val rid = r.optString("id")
                    val src = r.optString("source", "commitment")
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .clip(cardShape)
                            .background(dcs.surface)
                            .border(BorderStroke(1.dp, dcs.outlineVariant), cardShape)
                            .padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(r.optString("title"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                            Text(r.optString("reason"), style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                        }
                        Text(r.optString("context"), style = MaterialTheme.typography.bodySmall, color = dcs.onSurfaceVariant)
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            OutlinedButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "resume")) }) { Text(Tr.t("Resume")) }
                            OutlinedButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "delegate")) }) { Text(Tr.t("Delegate")) }
                            OutlinedButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "park")) }) { Text(Tr.t("Park")) }
                            TextButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "archive")) }) { Text(Tr.t("Archive")) }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Settings › Agents card for opting into Executive Focus (Chief of Staff). Off by default.
 */
@Composable
internal fun FocusSettingsCard() {
    val scope = rememberCoroutineScope()
    var enabled by remember { mutableStateOf(false) }
    var soloCalendar by remember { mutableStateOf(false) }
    var rhythm by remember { mutableStateOf("adaptive") }

    fun reload() {
        scope.launch {
            runCatching {
                val reply = DataClient.call("focus.get")
                val obj = reply.optJSONObject("result") ?: reply
                enabled = obj.optBoolean("enabled", false)
                soloCalendar = obj.optBoolean("soloCalendar", false)
                rhythm = obj.optString("rhythm", "adaptive")
            }
        }
    }

    fun setKey(key: String, value: String) {
        scope.launch {
            runCatching {
                DataClient.call("setting.set", JSONObject().put("key", key).put("value", value))
            }
            reload()
        }
    }

    LaunchedEffect(Unit) { reload() }

    SettingsCard(title = Tr.t("Executive Focus")) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(
                Modifier.fillMaxWidth().testTag("settings.focus.enabled"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column(Modifier.weight(1f).padding(end = 12.dp)) {
                    Text(Tr.t("Executive Focus (Chief of Staff)"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                    Text(
                        Tr.t("Opt-in Focus & Brief view and Uberbot activity-driven briefs, commitment radar, and End-of-Day Sweep."),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = enabled, onCheckedChange = { v -> enabled = v; setKey("focus.enabled", if (v) "on" else "off") })
            }
            if (enabled) {
                HorizontalDivider()
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text(Tr.t("Brief & sweep rhythm"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                        Text(
                            Tr.t("Adaptive follows your real message activity and stays silent during creative bursts."),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        FilterChip(selected = rhythm != "manual", onClick = { rhythm = "adaptive"; setKey("focus.rhythm", "adaptive") }, label = { Text(Tr.t("Adaptive")) })
                        FilterChip(selected = rhythm == "manual", onClick = { rhythm = "manual"; setKey("focus.rhythm", "manual") }, label = { Text(Tr.t("Manual")) })
                    }
                }
                HorizontalDivider()
                Row(
                    Modifier.fillMaxWidth().testTag("settings.focus.solo_calendar"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text(Tr.t("Solo personal calendar blocks"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                        Text(
                            Tr.t("Allow solo focus blocks with zero external attendees. Emails and external calendar invites always require 1-click approval."),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(checked = soloCalendar, onCheckedChange = { v -> soloCalendar = v; setKey("focus.solo_calendar", if (v) "on" else "off") })
                }
            }
        }
    }
}

/**
 * Opt-in Home toolbar button for Executive Focus (renders nothing when focus.enabled is OFF).
 */
@Composable
internal fun FocusToolbarButton(onOpen: () -> Unit) {
    var enabled by remember { mutableStateOf(false) }
    var pending by remember { mutableStateOf(0) }
    LaunchedEffect(DataClient.conn) {
        runCatching {
            val reply = DataClient.call("focus.get")
            val obj = reply.optJSONObject("result") ?: reply
            enabled = obj.optBoolean("enabled", false)
            pending = obj.optInt("pendingCount", 0)
        }
    }
    if (enabled) {
        TextButton(onClick = onOpen, modifier = Modifier.testTag("home.focus")) {
            val lbl = Tr.t("Focus")
            Text(if (pending > 0) "$lbl ($pending)" else lbl)
        }
    }
}
