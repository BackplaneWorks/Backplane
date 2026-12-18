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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

private val INLINE_MD_RE = Regex("""\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\((https?://[^\s)]+)\)|(https?://[^\s),;]+)""")

internal fun parseInlineMarkdown(raw: String, accent: androidx.compose.ui.graphics.Color, codeBg: androidx.compose.ui.graphics.Color): AnnotatedString =
    buildAnnotatedString {
        var last = 0
        for (m in INLINE_MD_RE.findAll(raw)) {
            if (m.range.first > last) append(raw.substring(last, m.range.first))
            val bold = m.groups[1]?.value
            val code = m.groups[2]?.value
            val linkText = m.groups[3]?.value
            val bareUrl = m.groups[5]?.value
            when {
                bold != null -> {
                    pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold))
                    append(bold)
                    pop()
                }
                code != null -> {
                    pushStyle(SpanStyle(color = accent, background = codeBg, fontFamily = BpMono))
                    append(code)
                    pop()
                }
                linkText != null -> {
                    pushStyle(SpanStyle(color = accent, textDecoration = TextDecoration.Underline))
                    append(linkText)
                    pop()
                }
                bareUrl != null -> {
                    pushStyle(SpanStyle(color = accent, textDecoration = TextDecoration.Underline))
                    append(bareUrl)
                    pop()
                }
            }
            last = m.range.last + 1
        }
        if (last < raw.length) append(raw.substring(last))
    }

private fun stagedPreviewParts(staged: JSONObject?): Pair<String, String> {
    if (staged == null) return "" to ""
    return when (staged.optString("type")) {
        "email_draft", "email_send" -> {
            val toArr = staged.optJSONArray("to")
            val to = if (toArr != null && toArr.length() > 0) {
                (0 until toArr.length()).mapNotNull { toArr.optString(it).takeIf(String::isNotEmpty) }.joinToString(", ")
            } else {
                staged.optString("to")
            }
            val subj = staged.optString("subject")
            val body = staged.optString("body").trim()
            val head = when {
                to.isNotEmpty() && subj.isNotEmpty() -> "$to · $subj"
                subj.isNotEmpty() -> subj
                else -> ""
            }
            head to body.take(180)
        }
        "calendar_invite", "calendar_create" -> {
            val sum = staged.optString("summary")
            val whenStr = staged.optString("when").ifEmpty { staged.optString("start") }
            val attArr = staged.optJSONArray("attendees")
            val att = if (attArr != null && attArr.length() > 0) {
                (0 until attArr.length()).mapNotNull { attArr.optString(it).takeIf(String::isNotEmpty) }
            } else emptyList()
            if (sum.isEmpty()) "" to "" else {
                val head = if (whenStr.isNotEmpty()) "$sum · $whenStr" else "$sum (${att.size})"
                head to att.joinToString(", ")
            }
        }
        "fab_release" -> {
            val oid = staged.optString("order_id")
            val note = staged.optString("summary").ifEmpty { staged.optString("note") }
            listOf(oid, note).filter { it.isNotEmpty() }.joinToString(" · ") to ""
        }
        "approve_pr" -> staged.optString("note").ifEmpty { staged.optString("url") } to ""
        else -> "" to ""
    }
}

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
    val warnAmber = Color(0xFFD99A2E)
    fun urgencyColor(u: String): Color = when (u) {
        "overdue", "urgent" -> dcs.error
        "soon" -> warnAmber
        else -> dcs.onSurfaceVariant
    }
    val soloOn = snap?.optBoolean("soloCalendar", false) == true
    val pillars = snap?.optJSONArray("pillars") ?: JSONArray()
    val decisions = snap?.optJSONArray("decisions") ?: JSONArray()
    val radar = snap?.optJSONArray("radar") ?: JSONArray()
    val morning = snap?.optJSONObject("morningBrief")
    val eod = snap?.optJSONObject("eodSweep")

    Surface(Modifier.fillMaxSize(), color = dcs.background, contentColor = dcs.onBackground) {
    Column(Modifier.fillMaxSize().background(dcs.background)) {
        DBar(
            title = Tr.t("Executive Focus"),
            back = back,
            trailing = {
                IconButton(onClick = { callFocus("focus.get") }) {
                    Icon(Icons.Default.Refresh, contentDescription = Tr.t("Refresh"), tint = dcs.onBackground)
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
                Text(streamed(errorText!!), color = dcs.error, style = MaterialTheme.typography.bodySmall)
            }

            // Guardrail strip (single brief selector lives inside the brief card below)
            Text(
                streamed(if (soloOn) Tr.t("Chief of Staff · Guardrails: emails & external invites staged · solo blocks on")
                else Tr.t("Chief of Staff · Guardrails: emails & external invites staged")),
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = BpUi),
                color = dcs.onSurfaceVariant,
            )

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
                val chipColors = FilterChipDefaults.filterChipColors(
                    selectedContainerColor = dcs.primary,
                    selectedLabelColor = dcs.onPrimary,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(selected = briefTab == "morning", onClick = { briefTab = "morning" }, colors = chipColors, label = { Text(Tr.t("Morning Brief"), fontFamily = BpUi) })
                    FilterChip(selected = briefTab == "eod", onClick = { briefTab = "eod" }, colors = chipColors, label = { Text(Tr.t("EOD Sweep"), fontFamily = BpUi) })
                }
                if (briefTab == "morning") {
                    if (morning == null) {
                        Text(Tr.t("No Morning Brief yet today. Tap Morning Brief to synthesize one."), style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant)
                    } else {
                        Text(streamed(morning.optString("summary")), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi))
                        val movers = morning.optJSONArray("topMovers") ?: JSONArray()
                        for (i in 0 until movers.length()) {
                            val m = movers.optJSONObject(i) ?: continue
                            val det = m.optString("detail")
                            val pt = m.optString("pillarTitle")
                            Column(
                                Modifier
                                    .fillMaxWidth()
                                    .clip(innerShape)
                                    .background(dcs.background)
                                    .padding(10.dp),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                    Text(streamed("0${i + 1} · ${m.optString("kind")}"), style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                                    if (det.isNotEmpty()) Text(streamed(det), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                                }
                                Text(streamed(m.optString("title")), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi), fontWeight = FontWeight.Medium)
                                if (pt.isNotEmpty()) Text(streamed(pt), style = MaterialTheme.typography.labelSmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant)
                            }
                        }
                    }
                } else {
                    if (eod == null) {
                        Text(Tr.t("No End-of-Day Sweep yet today. Tap EOD Sweep to summarize shipped work."), style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant)
                    } else {
                        val briefId = eod.optString("id")
                        Text(streamed(eod.optString("summary")), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi))
                        val shipped = eod.optJSONArray("shipped") ?: JSONArray()
                        for (i in 0 until shipped.length()) {
                            val s = shipped.optJSONObject(i) ?: continue
                            val proj = s.optString("project")
                            val ttl = s.optString("title")
                            val lbl = if (proj.isNotEmpty()) "$proj · $ttl" else ttl
                            Box(
                                Modifier
                                    .fillMaxWidth()
                                    .clip(innerShape)
                                    .background(dcs.background)
                                    .padding(horizontal = 10.dp, vertical = 6.dp),
                            ) {
                                Text(streamed(lbl), style = MaterialTheme.typography.labelSmall.copy(fontFamily = BpUi), color = Color(0xFF3FB950))
                            }
                        }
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
                                    Text(streamed(pr.optString("title")), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi), fontWeight = FontWeight.Medium)
                                    Text(streamed(pr.optString("prompt")), style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant, maxLines = 2)
                                }
                                if (launched.isNotEmpty()) {
                                    Text(Tr.t("Running overnight"), style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                                } else {
                                    Button(onClick = {
                                        callFocus("focus.overnight.launch", JSONObject().put("briefId", briefId).put("proposalId", pid))
                                    }) { Text(Tr.t("Run overnight"), fontFamily = BpUi) }
                                }
                            }
                        }
                    }
                }
            }

            // Zone 1: North Star / Focus Pillars
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(Tr.t("NORTH STAR · FOCUS PILLARS"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                Text(streamed("${pillars.length()}/5"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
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
                        val openD = p.optInt("openDecisions", 0)
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(streamed("0${i + 1}"), style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                            if (openD > 0) {
                                Text(streamed("$openD ${Tr.t("Waiting").lowercase()}"), style = MaterialTheme.typography.labelSmall, color = warnAmber)
                            }
                        }
                        Text(streamed(p.optString("title")), style = MaterialTheme.typography.titleSmall.copy(fontFamily = BpUi), fontWeight = FontWeight.SemiBold)
                        Text(streamed(p.optString("detail")), style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant)
                    }
                }
            }

            // Zone 2: Decisions Waiting on You
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(Tr.t("DECISIONS WAITING ON YOU"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                Text(streamed("${decisions.length()}"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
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
                            Text(streamed(d.optString("kindLabel")), style = MaterialTheme.typography.labelSmall, color = dcs.primary)
                            Text(streamed(d.optString("dueLabel")), style = MaterialTheme.typography.labelSmall, color = urgencyColor(d.optString("urgency", "normal")))
                        }
                        Text(streamed(d.optString("title")), style = MaterialTheme.typography.titleSmall.copy(fontFamily = BpUi), fontWeight = FontWeight.SemiBold)
                        Text(streamed(parseInlineMarkdown(d.optString("context"), dcs.primary, dcs.surfaceVariant)), style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant)
                        val (headPreview, prosePreview) = stagedPreviewParts(d.optJSONObject("stagedAction"))
                        if (headPreview.isNotEmpty()) {
                            Column(
                                Modifier
                                    .fillMaxWidth()
                                    .clip(innerShape)
                                    .background(dcs.background)
                                    .padding(10.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(streamed(parseInlineMarkdown(headPreview, dcs.primary, dcs.surfaceVariant)), style = MaterialTheme.typography.labelSmall, color = dcs.onSurface)
                                if (prosePreview.isNotEmpty()) {
                                    Text(streamed(prosePreview), style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi), color = dcs.onSurface)
                                }
                            }
                        }
                        Text(streamed(d.optString("guardrailNote")), style = MaterialTheme.typography.labelSmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant)
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            val cp = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                            Button(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "approve")) }, contentPadding = cp) { Text(Tr.t("Approve"), fontFamily = BpUi) }
                            OutlinedButton(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "delegate")) }, contentPadding = cp) { Text(Tr.t("Delegate"), fontFamily = BpUi) }
                            OutlinedButton(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "snooze")) }, contentPadding = cp) { Text(Tr.t("Snooze"), fontFamily = BpUi) }
                            TextButton(onClick = { callFocus("focus.decision.act", JSONObject().put("id", did).put("action", "drop")) }, contentPadding = cp) { Text(Tr.t("Drop"), fontFamily = BpUi) }
                        }
                    }
                }
            }

            // Zone 3: Drifting & Pending Radar
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(Tr.t("DRIFTING & PENDING RADAR"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
                Text(streamed("${radar.length()}"), style = MaterialTheme.typography.labelSmall, color = dcs.onSurfaceVariant)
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
                        val reasonStr = r.optString("reason")
                        val isIdle = reasonStr.startsWith("Idle")
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(streamed(r.optString("title")), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi), fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f).padding(end = 8.dp))
                            Text(streamed(reasonStr), style = MaterialTheme.typography.labelSmall, color = urgencyColor(r.optString("urgency", "soon")))
                        }
                        Text(streamed(parseInlineMarkdown(r.optString("context"), dcs.primary, dcs.surfaceVariant)), style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi), color = dcs.onSurfaceVariant)
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            val cp = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                            if (isIdle) {
                                Button(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "delegate")) }, contentPadding = cp) { Text(Tr.t("Delegate"), fontFamily = BpUi) }
                                TextButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "resume")) }, contentPadding = cp) { Text(Tr.t("Resume"), fontFamily = BpUi) }
                            } else {
                                Button(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "resume")) }, contentPadding = cp) { Text(Tr.t("Resume"), fontFamily = BpUi) }
                                TextButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "delegate")) }, contentPadding = cp) { Text(Tr.t("Delegate"), fontFamily = BpUi) }
                            }
                            TextButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "park")) }, contentPadding = cp) { Text(Tr.t("Park"), fontFamily = BpUi) }
                            TextButton(onClick = { callFocus("focus.radar.act", JSONObject().put("id", rid).put("source", src).put("action", "archive")) }, contentPadding = cp) { Text(Tr.t("Archive"), fontFamily = BpUi) }
                        }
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
                DataClient.call("focus.setting.set", JSONObject().put("key", key).put("value", value))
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
                    Text(Tr.t("Executive Focus (Chief of Staff)"), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi), fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface)
                    Text(
                        Tr.t("Opt-in Focus & Brief view and Uberbot activity-driven briefs, commitment radar, and End-of-Day Sweep."),
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi),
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
                        Text(Tr.t("Brief & sweep rhythm"), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi), fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface)
                        Text(
                            Tr.t("Adaptive follows your real message activity and stays silent during creative bursts."),
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    val setChipColors = FilterChipDefaults.filterChipColors(
                        selectedContainerColor = MaterialTheme.colorScheme.primary,
                        selectedLabelColor = MaterialTheme.colorScheme.onPrimary,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        FilterChip(selected = rhythm != "manual", onClick = { rhythm = "adaptive"; setKey("focus.rhythm", "adaptive") }, colors = setChipColors, label = { Text(Tr.t("Adaptive"), fontFamily = BpUi) })
                        FilterChip(selected = rhythm == "manual", onClick = { rhythm = "manual"; setKey("focus.rhythm", "manual") }, colors = setChipColors, label = { Text(Tr.t("Manual"), fontFamily = BpUi) })
                    }
                }
                HorizontalDivider()
                Row(
                    Modifier.fillMaxWidth().testTag("settings.focus.solo_calendar"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text(Tr.t("Solo personal calendar blocks"), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = BpUi), fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurface)
                        Text(
                            Tr.t("Allow solo focus blocks with zero external attendees. Emails and external calendar invites always require 1-click approval."),
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = BpUi),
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
 * Uses BpUi system sans-serif + compact accent badge matching GPUI, Web, and iOS.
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
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    Tr.t("Focus"),
                    fontFamily = BpUi,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                if (pending > 0) {
                    Surface(
                        color = MaterialTheme.colorScheme.primary,
                        shape = RoundedCornerShape(10.dp),
                    ) {
                        Text(
                            streamed("$pending"),
                            fontFamily = BpMono,
                            fontSize = 11.sp,
                            fontWeight = FontWeight.Bold,
                            color = MaterialTheme.colorScheme.onPrimary,
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                        )
                    }
                }
            }
        }
    }
}

/**
 * Opt-in Focus pane entry card shown inside Home › FOCUS when Executive Focus has pending decisions,
 * replacing the "All clear · Nothing needs you" empty card so the badge and pane never contradict.
 */
@Composable
internal fun FocusHomeCard(pending: Int, onOpen: () -> Unit) {
    Surface(
        onClick = onOpen,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 14.dp, vertical = 10.dp)
            .testTag("home.focus.card"),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    Tr.t("Executive Focus"),
                    fontFamily = BpUi,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    Tr.t("Chief of Staff"),
                    fontFamily = BpUi,
                    fontSize = 12.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (pending > 0) {
                Surface(
                    color = MaterialTheme.colorScheme.primary,
                    shape = RoundedCornerShape(10.dp),
                ) {
                    Text(
                        streamed("$pending"),
                        fontFamily = BpMono,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.Bold,
                        color = MaterialTheme.colorScheme.onPrimary,
                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
            }
        }
    }
}
