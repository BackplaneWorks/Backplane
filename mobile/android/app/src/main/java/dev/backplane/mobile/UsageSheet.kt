package dev.backplane.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

// MARK: - Pure Data Models (matches host `present/tokstats.rs` `usage` schema)

data class UsageCtxData(
    val big: String,
    val line: String,
    val room: String,
    val hint: String,
    val tip: String,
    val tone: String,
    val frac: Float,
)

data class UsageFeedData(
    val label: String,
    val value: String,
    val sub: String,
    val meter: String,
    val tip: String,
    val frac: Float?,
)

data class UsageSessionData(
    val label: String,
    val value: String,
    val tip: String,
)

data class UsageTurnPartData(
    val key: String,
    val label: String,
    val short: String,
    val exact: String,
    val frac: Float,
)

data class UsageTurnData(
    val title: String,
    val live: Boolean,
    val total: String,
    val cost: String,
    val meta: String,
    val parts: List<UsageTurnPartData>,
)

data class UsageSparkBarData(
    val frac: Float,
    val tokens: String,
    val model: String,
    val age: String,
    val colorIdx: Int,
    val tip: String,
)

data class UsageTotalData(
    val title: String,
    val tokens: String,
    val cost: String,
    val sub: String,
    val taskDelta: String,
    val spark: List<Float>,
    val sparkBars: List<UsageSparkBarData>,
    val sparkTip: String,
)

data class UsageModelRoleData(
    val model: String,
    val provider: String,
    val roles: List<String>,
    val turnsLabel: String,
    val tokens: String,
    val cacheHitLabel: String,
    val cost: String,
    val priced: Boolean,
    val share: Float,
    val colorIdx: Int,
    val input: String = "",
    val cacheRead: String = "",
    val output: String = "",
    val roleBreakdownLine: String = "",
    val tip: String,
)

data class UsageBreakdownCell(
    val key: String,
    val label: String,
    val value: String,
)

data class UsageBudgetButtonData(
    val label: String,
    val action: String,
    val value: String,
)

data class UsageBudgetData(
    val limit: String,
    val spent: String,
    val frac: Float,
    val reached: Boolean,
    val buttons: List<UsageBudgetButtonData>,
)

data class UsageActionData(
    val id: String,
    val label: String,
    val tip: String,
)

data class UsageComboData(
    val account: String,
    val left: Int?,
    val tone: String,
)

data class UsagePayloadData(
    val kind: String,
    val botName: String,
    val model: String,
    val window: String,
    val ctx: UsageCtxData?,
    val ctxNote: String,
    val feeds: List<UsageFeedData>,
    val session: List<UsageSessionData>,
    val turns: List<UsageTurnData>,
    val totals: List<UsageTotalData>,
    val modelRoles: List<UsageModelRoleData>,
    val modelRolesTitle: String = "",
    val modelRolesTotal: String = "",
    val unpricedNote: String,
    val lanesNote: String,
    val budget: UsageBudgetData?,
    val actions: List<UsageActionData>,
    val note: String,
)

// MARK: - Pure Parsers & Helpers (unit-testable without Android runtime)

private fun JSONObject.objList(key: String): List<JSONObject> =
    optJSONArray(key)?.let { a -> (0 until a.length()).mapNotNull(a::optJSONObject) }.orEmpty()

private fun JSONObject.strList(key: String): List<String> =
    optJSONArray(key)?.let { a -> (0 until a.length()).mapNotNull { i -> a.optString(i).takeIf(String::isNotEmpty) } }.orEmpty()

private fun JSONArray?.floatList(): List<Float> =
    if (this == null) emptyList() else (0 until length()).map { optDouble(it, 0.0).toFloat() }

fun usageSparkBarHeightDp(frac: Float, maxDp: Float): Float {
    val c = if (frac.isFinite()) frac.coerceIn(0f, 1f) else 0f
    return if (c > 0f) (c * maxDp).coerceIn(2f, maxDp.coerceAtLeast(2f)) else 1f
}

fun compactUnpricedNoteFromJson(u: JSONObject): String {
    val note = u.optString("unpricedNote").trim()
    if (note.isNotEmpty()) return note
    val items = u.strList("unpriced")
        .map { it.removePrefix("No cost data for ").trim() }
        .filter { it.isNotEmpty() }
    return when {
        items.isEmpty() -> ""
        items.size == 1 -> "1 model has no published rate: ${items[0]}"
        items.size <= 3 -> "${items.size} models have no published rate: ${items.joinToString(", ")}"
        else -> "${items.size} models have no published rate: ${items.take(2).joinToString(", ")}, +${items.size - 2} more"
    }
}

fun parseUsageCombo(o: JSONObject?): UsageComboData? {
    if (o == null) return null
    val acct = o.optString("account")
    if (acct.isEmpty()) return null
    val left = if (o.has("left") && !o.isNull("left")) o.optInt("left") else null
    return UsageComboData(acct, left, o.optString("tone"))
}

fun parseUsagePayload(u: JSONObject): UsagePayloadData {
    val ctx = u.optJSONObject("ctx")?.let { c ->
        UsageCtxData(
            big = c.optString("big"),
            line = c.optString("line"),
            room = c.optString("room"),
            hint = c.optString("hint"),
            tip = c.optString("tip"),
            tone = c.optString("tone"),
            frac = c.optDouble("frac", 0.0).toFloat().coerceIn(0f, 1f),
        )
    }
    val feeds = u.objList("feeds").map { f ->
        UsageFeedData(
            label = f.optString("label"),
            value = f.optString("value"),
            sub = f.optString("sub"),
            meter = f.optString("meter"),
            tip = f.optString("tip"),
            frac = if (f.has("frac") && !f.isNull("frac")) f.optDouble("frac", 0.0).toFloat() else null,
        )
    }
    val session = u.objList("session").map { s ->
        UsageSessionData(s.optString("label"), s.optString("value"), s.optString("tip"))
    }
    val turns = u.objList("turns").map { t ->
        UsageTurnData(
            title = t.optString("title"),
            live = t.optBoolean("live", false),
            total = t.optString("total"),
            cost = t.optString("cost"),
            meta = t.optString("meta"),
            parts = t.objList("parts").map { p ->
                UsageTurnPartData(
                    key = p.optString("key"),
                    label = p.optString("label"),
                    short = p.optString("short"),
                    exact = p.optString("exact"),
                    frac = p.optDouble("frac", 0.0).toFloat().coerceIn(0f, 1f),
                )
            },
        )
    }
    val totals = u.objList("totals").map { t ->
        UsageTotalData(
            title = t.optString("title"),
            tokens = t.optString("tokens"),
            cost = t.optString("cost"),
            sub = t.optString("sub"),
            taskDelta = t.optString("taskDelta"),
            spark = t.optJSONArray("spark").floatList(),
            sparkBars = t.objList("sparkBars").map { b ->
                UsageSparkBarData(
                    frac = b.optDouble("frac", 0.0).toFloat().coerceIn(0f, 1f),
                    tokens = b.optString("tokens"),
                    model = b.optString("model"),
                    age = b.optString("age"),
                    colorIdx = b.optInt("colorIdx", 0),
                    tip = b.optString("tip"),
                )
            },
            sparkTip = t.optString("sparkTip"),
        )
    }
    val modelRoles = u.objList("modelRoles").mapIndexed { idx, mr ->
        val priced = mr.optBoolean("priced", true)
        val rawCost = mr.optString("cost")
        UsageModelRoleData(
            model = mr.optString("model"),
            provider = mr.optString("provider"),
            roles = mr.strList("roles"),
            turnsLabel = mr.optString("turnsLabel"),
            tokens = mr.optString("tokens"),
            cacheHitLabel = mr.optString("cacheHitLabel"),
            cost = if (!priced || rawCost.isEmpty()) "—" else rawCost,
            priced = priced,
            share = mr.optDouble("share", 0.0).toFloat().coerceIn(0f, 1f),
            colorIdx = mr.optInt("colorIdx", idx),
            input = mr.optString("input"),
            cacheRead = mr.optString("cacheRead"),
            output = mr.optString("output"),
            roleBreakdownLine = mr.optString("roleBreakdownLine"),
            tip = mr.optString("tip"),
        )
    }
    val budget = u.optJSONObject("budget")?.let { b ->
        UsageBudgetData(
            limit = b.optString("limit"),
            spent = b.optString("spent"),
            frac = b.optDouble("frac", 0.0).toFloat().coerceIn(0f, 1f),
            reached = b.optBoolean("reached", false),
            buttons = b.objList("buttons").map { btn ->
                UsageBudgetButtonData(btn.optString("label"), btn.optString("action"), btn.optString("value"))
            },
        )
    }
    val actions = u.objList("actions").map { a ->
        UsageActionData(a.optString("id"), a.optString("label"), a.optString("tip"))
    }
    return UsagePayloadData(
        kind = u.optString("kind"),
        botName = u.optString("botName"),
        model = u.optString("model"),
        window = u.optString("window"),
        ctx = ctx,
        ctxNote = u.optString("ctxNote"),
        feeds = feeds,
        session = session,
        turns = turns,
        totals = totals,
        modelRoles = modelRoles,
        modelRolesTitle = u.optString("modelRolesTitle"),
        modelRolesTotal = u.optString("modelRolesTotal"),
        unpricedNote = compactUnpricedNoteFromJson(u),
        lanesNote = u.optString("lanesNote"),
        budget = budget,
        actions = actions,
        note = u.optString("note"),
    )
}

// MARK: - Palette matching assets/web/style.css

private fun usagePaletteColor(dark: Boolean, name: String): Color = when (name) {
    "accent" -> Color(if (dark) 0xFF5FB3FF else 0xFF1F6FD1)
    "input" -> Color(if (dark) 0xFFB48CFF else 0xFF7446D0)
    "ok" -> Color(if (dark) 0xFF58C28A else 0xFF1C8550)
    "queued" -> Color(if (dark) 0xFF4FC1C9 else 0xFF127C84)
    "waiting" -> Color(if (dark) 0xFFE07BD0 else 0xFFA3399A)
    "warn" -> Color(if (dark) 0xFFE3B341 else 0xFF9A6700)
    "bad" -> Color(if (dark) 0xFFF06A6A else 0xFFC93434)
    else -> Color(if (dark) 0xFF5FB3FF else 0xFF1F6FD1)
}

private fun usagePartColor(dark: Boolean, key: String): Color = when (key) {
    "input" -> usagePaletteColor(dark, "input")
    "cread" -> usagePaletteColor(dark, "accent")
    "cwrite" -> usagePaletteColor(dark, "queued")
    else -> usagePaletteColor(dark, "ok")
}

private fun usageModelColor(dark: Boolean, idx: Int): Color {
    val keys = listOf("accent", "input", "ok", "queued", "waiting", "warn")
    return usagePaletteColor(dark, keys[(idx.coerceAtLeast(0)) % keys.size])
}

internal fun shortTokenCount(raw: String): String {
    val trimmed = raw.trim()
    val digits = trimmed.replace(",", "")
    val n = digits.toDoubleOrNull()
    if (n == null || !trimmed.all { it.isDigit() || it == ',' }) return trimmed
    return when {
        n >= 1_000_000_000.0 -> String.format(java.util.Locale.US, "%.1fB", n / 1_000_000_000.0)
        n >= 100_000_000.0 -> String.format(java.util.Locale.US, "%.0fM", n / 1_000_000.0)
        n >= 1_000_000.0 -> String.format(java.util.Locale.US, "%.1fM", n / 1_000_000.0)
        n >= 100_000.0 -> String.format(java.util.Locale.US, "%.0fk", n / 1_000.0)
        n >= 1_000.0 -> String.format(java.util.Locale.US, "%.1fk", n / 1_000.0)
        else -> n.toLong().toString()
    }
}

internal fun parseUsageModelBreakdown(mr: UsageModelRoleData): List<UsageBreakdownCell> {
    if (mr.input.isNotEmpty() && mr.cacheRead.isNotEmpty() && mr.output.isNotEmpty()) {
        return listOf(
            UsageBreakdownCell("input", "Input", mr.input),
            UsageBreakdownCell("cread", "Cache read", mr.cacheRead),
            UsageBreakdownCell("out", "Output", mr.output),
        )
    }
    if (mr.tip.isEmpty()) return emptyList()
    fun capture(pattern: String): String? =
        Regex(pattern, RegexOption.IGNORE_CASE).find(mr.tip)?.groupValues?.getOrNull(1)?.let(::shortTokenCount)
    val inp = capture("""([\d.,]+[kMB]?)\s+in\b""") ?: capture("""Input\s+([\d.,]+[kMB]?)""")
    val cread = capture("""([\d.,]+[kMB]?)\s+cache\b""") ?: capture("""Cache(?:\s+read)?\s+([\d.,]+[kMB]?)""")
    val out = capture("""([\d.,]+[kMB]?)\s+out\b""") ?: capture("""Output\s+([\d.,]+[kMB]?)""")
    return buildList {
        if (inp != null) add(UsageBreakdownCell("input", "Input", inp))
        if (cread != null) add(UsageBreakdownCell("cread", "Cache read", cread))
        if (out != null) add(UsageBreakdownCell("out", "Output", out))
    }
}

// MARK: - Dialog Wrapper (fetches `thread.usage` over data/1)

@Composable
internal fun UsageSheetDialog(
    thread: String,
    memory: DMemory? = null,
    close: () -> Unit,
    onSwitchModel: () -> Unit = {},
    onCompact: () -> Unit = {},
) {
    val scope = rememberCoroutineScope()
    val dark = appDark()
    var payload by remember(thread) { mutableStateOf<UsagePayloadData?>(null) }
    var combo by remember(thread) { mutableStateOf<UsageComboData?>(null) }
    var busy by remember(thread) { mutableStateOf(false) }
    var error by remember(thread) { mutableStateOf("") }
    // why the hub did not take a budget button; stays until the next press (`load` clears only `error`)
    var refused by remember(thread) { mutableStateOf("") }

    suspend fun load() {
        if (busy) return
        busy = true
        error = ""
        try {
            val res = DataClient.call("thread.usage", JSONObject().put("thread", thread))
            val u = res.optJSONObject("usage")
            payload = u?.let(::parseUsagePayload)
            combo = parseUsageCombo(res.optJSONObject("combo"))
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message.orEmpty().ifBlank { Msg.android_failed_generic }
        } finally {
            busy = false
        }
    }

    LaunchedEffect(thread) { load() }

    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier
                .fillMaxWidth(0.95f)
                .fillMaxHeight(0.9f)
                .clip(dShapeDialog)
                .background(dcs.surface)
                .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeDialog)
                .testTag("usage.sheet"),
        ) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(dcs.surfaceVariant)
                    .padding(horizontal = 14.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    Tr.t("Usage & Models"),
                    Modifier.weight(1f),
                    color = dcs.onSurface,
                    fontFamily = BpUi,
                    fontWeight = FontWeight.SemiBold,
                    fontSize = 15.sp,
                )
                TextButton(onClick = { scope.launch { load() } }, enabled = !busy) {
                    Text(Tr.t("Refresh"), fontFamily = BpUi)
                }
                TextButton(onClick = close) {
                    Text(Tr.t("Close"), fontFamily = BpUi)
                }
            }
            DLine()
            if (refused.isNotEmpty()) {
                Text(
                    streamed(refused),
                    Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp).testTag("usage.refused"),
                    color = dcs.error,
                    fontFamily = BpUi,
                    fontSize = 13.sp,
                )
            }
            if (payload != null && error.isNotEmpty()) {
                Text(streamed(error), Modifier.padding(14.dp), color = dcs.error, fontSize = 13.sp)
            }
            when {
                payload != null -> UsageSheetContent(
                    usage = payload!!,
                    combo = combo,
                    memory = memory,
                    dark = dark,
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    onAction = { id ->
                        close()
                        if (id == "model") onSwitchModel()
                        else if (id == "compact") onCompact()
                    },
                    onBudgetAction = { action, value ->
                        scope.launch {
                            refused = ""
                            try {
                                DataClient.call(
                                    "thread.budget",
                                    JSONObject().put("thread", thread).put("action", action).put("value", value),
                                )
                            } catch (e: kotlinx.coroutines.CancellationException) {
                                throw e
                            } catch (e: Exception) {
                                refused = if (DataClient.conn == DataClient.Conn.ONLINE) Tr.t(e.message.orEmpty()) else Msg.android_link_offline
                            }
                            load()
                        }
                    },
                )
                busy -> Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(strokeWidth = 2.dp, modifier = Modifier.size(24.dp))
                }
                error.isNotEmpty() -> Box(Modifier.weight(1f).fillMaxWidth().padding(20.dp), contentAlignment = Alignment.Center) {
                    Text(streamed(error), color = dcs.error, fontFamily = BpUi, fontSize = 13.sp)
                }
                else -> Box(Modifier.weight(1f).fillMaxWidth().padding(20.dp), contentAlignment = Alignment.Center) {
                    Text(Tr.t("No usage data yet."), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp)
                }
            }
        }
    }
}

// MARK: - Pure Sheet Content (reusable in dialog & snapshot tests)

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun UsageSheetContent(
    usage: UsagePayloadData,
    combo: UsageComboData? = null,
    memory: DMemory? = null,
    dark: Boolean = appDark(),
    initialSelectedSpark: Int? = null,
    initialExpandedModel: Int? = null,
    modifier: Modifier = Modifier,
    onAction: (String) -> Unit = {},
    onBudgetAction: (String, String) -> Unit = { _, _ -> },
) {
    var selectedSpark by remember(usage, initialSelectedSpark) { mutableStateOf<Int?>(initialSelectedSpark) }
    var expandedModel by remember(usage, initialExpandedModel) { mutableStateOf<Int?>(initialExpandedModel) }

    LazyColumn(
        modifier = modifier.background(dcs.surface),
        contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        // 1. Hero Context Window Card
        item {
            UsageCard {
                FlowRow(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        streamed(usage.model),
                        color = dcs.onSurface,
                        fontFamily = BpUi,
                        fontWeight = FontWeight.Bold,
                        fontSize = 15.sp,
                    )
                    if (usage.window.isNotEmpty()) {
                        Text(streamed(Tr.t(usage.window)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp)
                    }
                    if (usage.botName.isNotEmpty()) {
                        Spacer(Modifier.weight(1f))
                        Text(streamed(usage.botName), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp)
                    }
                }
                if (usage.ctx != null) {
                    val ctx = usage.ctx
                    val tone = usagePaletteColor(dark, ctx.tone.ifEmpty { "accent" })
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.Bottom,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            streamed(ctx.big),
                            color = tone,
                            fontFamily = BpMono,
                            fontWeight = FontWeight.Bold,
                            fontSize = 23.sp,
                        )
                        if (ctx.line.isNotEmpty()) {
                            Text(streamed(Tr.t(ctx.line)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, modifier = Modifier.padding(bottom = 2.dp))
                        }
                        Spacer(Modifier.weight(1f))
                        if (ctx.room.isNotEmpty()) {
                            Text(streamed(Tr.t(ctx.room)), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.5.sp, modifier = Modifier.padding(bottom = 2.dp))
                        }
                    }
                    Box(Modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(3.dp)).background(dcs.outlineVariant)) {
                        Box(Modifier.fillMaxHeight().fillMaxWidth(ctx.frac).background(tone))
                    }
                    if (ctx.hint.isNotEmpty()) {
                        Text(streamed(Tr.t(ctx.hint)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.5.sp)
                    }
                } else if (usage.ctxNote.isNotEmpty()) {
                    Text(streamed(Tr.t(usage.ctxNote)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp)
                }
            }
        }

        if (memory != null) item { UsageCard { MemoryBar(memory) } }

        // 2. Bot Feeds & Session
        if (usage.feeds.isNotEmpty() || usage.session.isNotEmpty()) {
            item {
                UsageCard {
                    UsageSectionHeader("Each turn starts with")
                    usage.feeds.forEach { f ->
                        Row(
                            Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(streamed(Tr.t(f.label)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.5.sp, modifier = Modifier.width(72.dp), maxLines = 1)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                                Text(
                                    streamed(Tr.t(f.value)),
                                    color = dcs.onSurface,
                                    fontFamily = BpUi,
                                    fontSize = 12.sp,
                                )
                                if (f.sub.isNotEmpty()) {
                                    Text(
                                        streamed(Tr.t(f.sub)),
                                        color = dcs.onSurfaceVariant,
                                        fontFamily = BpUi,
                                        fontSize = 10.5.sp,
                                    )
                                }
                            }
                            if (f.meter.isNotEmpty()) {
                                Text(streamed(f.meter), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 10.5.sp, maxLines = 1)
                            }
                            if (f.frac != null) {
                                Box(Modifier.width(28.dp).height(4.dp).clip(RoundedCornerShape(2.dp)).background(dcs.outlineVariant)) {
                                    Box(Modifier.fillMaxHeight().fillMaxWidth(f.frac.coerceIn(0.02f, 1f)).background(dcs.onSurfaceVariant))
                                }
                            }
                        }
                    }
                    if (usage.session.isNotEmpty()) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            usage.session.forEach { s ->
                                Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text(streamed(Tr.t(s.label)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp)
                                    Text(streamed(Tr.t(s.value)), color = dcs.onSurface, fontFamily = BpUi, fontWeight = FontWeight.Medium, fontSize = 11.sp)
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. Live / Last Turn
        usage.turns.forEach { turn ->
            item {
                UsageCard {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (turn.live) {
                            Box(Modifier.size(6.dp).clip(CircleShape).background(usagePaletteColor(dark, "accent")))
                        }
                        UsageSectionHeader(turn.title)
                        Spacer(Modifier.weight(1f))
                        Text(
                            streamed(if (turn.cost.isNotEmpty()) "${turn.total} · ${turn.cost}" else turn.total),
                            color = dcs.onSurface,
                            fontFamily = BpMono,
                            fontWeight = FontWeight.SemiBold,
                            fontSize = 12.sp,
                        )
                    }
                    if (turn.parts.isNotEmpty()) {
                        Row(Modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(3.dp)).background(dcs.outlineVariant)) {
                            turn.parts.filter { it.frac > 0f }.forEach { p ->
                                Box(Modifier.fillMaxHeight().weight(p.frac).background(usagePartColor(dark, p.key)))
                            }
                        }
                        turn.parts.chunked(2).forEach { pair ->
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                                pair.forEach { p ->
                                    Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                        Box(Modifier.size(7.dp).background(usagePartColor(dark, p.key)))
                                        Text(streamed(Tr.t(p.label)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, modifier = Modifier.weight(1f), maxLines = 1)
                                        Text(streamed(p.short), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp, textAlign = TextAlign.End)
                                    }
                                }
                                if (pair.size == 1) Spacer(Modifier.weight(1f))
                            }
                        }
                    }
                    if (turn.meta.isNotEmpty()) {
                        Text(streamed(Tr.t(turn.meta)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.5.sp)
                    }
                }
            }
        }

        // 4. Totals + Interactive 24-Turn Sparkline
        if (usage.totals.isNotEmpty()) {
            item {
                UsageCard {
                    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        usage.totals.forEachIndexed { idx, tot ->
                            if (idx > 0) {
                                Box(Modifier.width(1.dp).fillMaxHeight().background(dcs.outlineVariant))
                            }
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                UsageSectionHeader(tot.title)
                                Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text(streamed(tot.tokens), color = dcs.onSurface, fontFamily = BpMono, fontWeight = FontWeight.Bold, fontSize = 17.sp)
                                    if (tot.tokens.isNotEmpty()) {
                                        Text(Tr.t("tokens"), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.5.sp, modifier = Modifier.padding(bottom = 1.dp))
                                    }
                                }
                                if (tot.cost.isNotEmpty()) {
                                    Text(streamed(Tr.t(tot.cost)), color = dcs.onSurface, fontFamily = BpMono, fontWeight = FontWeight.Medium, fontSize = 13.sp)
                                }
                                if (tot.sub.isNotEmpty()) {
                                    Column(verticalArrangement = Arrangement.spacedBy(1.dp)) {
                                        Tr.t(tot.sub).split(" · ").map(String::trim).filter(String::isNotEmpty).forEach { seg ->
                                            Text(streamed(seg), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp)
                                        }
                                    }
                                }
                                if (tot.taskDelta.isNotEmpty()) {
                                    Text(streamed(Tr.t(tot.taskDelta)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp)
                                }
                            }
                        }
                    }

                    val first = usage.totals.first()
                    if (first.sparkBars.isNotEmpty()) {
                        val distinctModels = remember(first.sparkBars) {
                            val seen = LinkedHashMap<String, Int>()
                            first.sparkBars.forEach { b ->
                                if (b.model.isNotEmpty() && !seen.containsKey(b.model)) seen[b.model] = b.colorIdx
                            }
                            seen.entries.map { it.key to it.value }
                        }
                        val multiModel = distinctModels.size > 1
                        val active = selectedSpark?.let { first.sparkBars.getOrNull(it) }

                        Column(Modifier.fillMaxWidth().padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                            FlowRow(
                                Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                UsageSectionHeader(first.sparkTip.ifEmpty { "Last ${first.sparkBars.size} turns" })
                                if (active != null) {
                                    val readout = active.tip.ifEmpty {
                                        listOf(active.tokens, active.model, active.age).filter(String::isNotEmpty).joinToString(" · ")
                                    }
                                    Text(streamed(readout), color = dcs.onSurface, fontFamily = BpMono, fontSize = 10.5.sp)
                                }
                            }
                            Row(
                                Modifier.fillMaxWidth().height(28.dp),
                                verticalAlignment = Alignment.Bottom,
                                horizontalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                first.sparkBars.forEachIndexed { bi, bar ->
                                    val h = usageSparkBarHeightDp(bar.frac, 28f)
                                    val col = if (multiModel) usageModelColor(dark, bar.colorIdx) else usagePaletteColor(dark, "accent")
                                    val isSel = selectedSpark == bi
                                    Box(
                                        Modifier
                                            .weight(1f)
                                            .fillMaxHeight()
                                            .background(if (isSel) dcs.surfaceContainerHigh else Color.Transparent)
                                            .clickable { selectedSpark = if (isSel) null else bi },
                                        contentAlignment = Alignment.BottomCenter,
                                    ) {
                                        Box(
                                            Modifier
                                                .fillMaxWidth()
                                                .height(h.dp)
                                                .background(col.copy(alpha = if (bar.frac > 0f) (if (isSel) 1f else 0.85f) else 0.25f)),
                                        )
                                    }
                                }
                            }
                            if (multiModel) {
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    distinctModels.take(4).forEach { (m, ci) ->
                                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                            Box(Modifier.size(7.dp).background(usageModelColor(dark, ci)))
                                            Text(streamed(m), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 10.5.sp)
                                        }
                                    }
                                }
                            }
                        }
                    } else if (first.spark.isNotEmpty()) {
                        Column(Modifier.fillMaxWidth().padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            if (first.sparkTip.isNotEmpty()) UsageSectionHeader(first.sparkTip)
                            Row(Modifier.fillMaxWidth().height(22.dp), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                                first.spark.forEach { v ->
                                    Box(
                                        Modifier
                                            .weight(1f)
                                            .height(usageSparkBarHeightDp(v, 22f).dp)
                                            .background(usagePaletteColor(dark, "accent").copy(alpha = 0.75f)),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        // 5. Unified "Models & roles" table
        if (usage.modelRoles.isNotEmpty()) {
            item {
                UsageCard {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        UsageSectionHeader(usage.modelRolesTitle.ifEmpty { "Models & roles" })
                        Spacer(Modifier.weight(1f))
                        Text(
                            streamed(usage.modelRolesTotal.ifEmpty { Tr.t("TOKENS · COST") }),
                            color = dcs.onSurfaceVariant,
                            fontFamily = BpMono,
                            fontSize = 10.sp,
                        )
                    }
                    usage.modelRoles.forEachIndexed { idx, mr ->
                        val col = usageModelColor(dark, mr.colorIdx)
                        val meta = listOf(mr.turnsLabel, mr.cacheHitLabel).filter(String::isNotEmpty).joinToString(" · ")
                        val breakdown = remember(mr) { parseUsageModelBreakdown(mr) }
                        val canExpand = breakdown.isNotEmpty() || mr.tip.isNotEmpty()
                        val isExpanded = expandedModel == idx
                        val rowBg = if (isExpanded) Color(if (dark) 0xFF232833 else 0xFFEAE7E0) else Color.Transparent
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(dRPill))
                                .background(rowBg)
                                .clickable(enabled = canExpand) { expandedModel = if (isExpanded) null else idx }
                                .padding(horizontal = if (isExpanded) 6.dp else 0.dp, vertical = if (isExpanded) 5.dp else 2.dp),
                            verticalArrangement = Arrangement.spacedBy(3.dp),
                        ) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                Box(Modifier.size(7.dp).background(col))
                                FlowRow(
                                    Modifier.weight(1f),
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                    verticalArrangement = Arrangement.spacedBy(1.dp),
                                ) {
                                    Text(
                                        streamed(Tr.t(mr.model)),
                                        color = dcs.onSurface,
                                        fontFamily = BpUi,
                                        fontWeight = FontWeight.SemiBold,
                                        fontSize = 12.5.sp,
                                    )
                                    if (mr.provider.isNotEmpty()) {
                                        Text(
                                            streamed(mr.provider),
                                            color = dcs.onSurfaceVariant,
                                            fontFamily = BpUi,
                                            fontSize = 11.sp,
                                        )
                                    }
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Text(streamed(mr.tokens), color = dcs.onSurface, fontFamily = BpMono, fontWeight = FontWeight.SemiBold, fontSize = 12.sp, textAlign = TextAlign.End)
                                    Text(streamed(mr.cost), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 12.sp, textAlign = TextAlign.End, modifier = Modifier.widthIn(min = 50.dp))
                                }
                            }
                            if (mr.roles.isNotEmpty() || meta.isNotEmpty()) {
                                Column(Modifier.fillMaxWidth().padding(start = 13.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    if (mr.roles.isNotEmpty()) {
                                        FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                            mr.roles.forEach { role ->
                                                Text(
                                                    streamed(Tr.t(role)),
                                                    color = dcs.onSurfaceVariant,
                                                    fontFamily = BpUi,
                                                    fontSize = 10.sp,
                                                    lineHeight = 12.sp,
                                                    modifier = Modifier
                                                        .clip(RoundedCornerShape(dRPill))
                                                        .background(dcs.surfaceContainerHigh)
                                                        .border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(dRPill))
                                                        .padding(horizontal = 5.dp, vertical = 1.dp),
                                                )
                                            }
                                        }
                                    }
                                    if (meta.isNotEmpty()) {
                                        Text(streamed(meta), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 10.sp)
                                    }
                                }
                            }
                            if (mr.share > 0f) {
                                Box(Modifier.fillMaxWidth().padding(start = 13.dp).height(2.5.dp).clip(RoundedCornerShape(1.dp)).background(dcs.outlineVariant)) {
                                    Box(Modifier.fillMaxHeight().fillMaxWidth(mr.share.coerceIn(0.02f, 1f)).background(col.copy(alpha = 0.75f)))
                                }
                            }
                            if (isExpanded) {
                                if (mr.roleBreakdownLine.isNotEmpty()) {
                                    Text(
                                        streamed(mr.roleBreakdownLine),
                                        color = dcs.onSurfaceVariant,
                                        fontFamily = BpMono,
                                        fontSize = 10.sp,
                                        modifier = Modifier.padding(start = 13.dp, top = 2.dp),
                                    )
                                }
                                if (breakdown.isNotEmpty()) {
                                    Row(
                                        Modifier
                                            .fillMaxWidth()
                                            .padding(start = 13.dp, top = 3.dp)
                                            .clip(RoundedCornerShape(dRPill))
                                            .background(dcs.surface)
                                            .border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(dRPill))
                                            .padding(horizontal = 8.dp, vertical = 6.dp),
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        breakdown.forEach { cell ->
                                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                                    Box(Modifier.size(6.dp).background(usagePartColor(dark, cell.key)))
                                                    Text(streamed(Tr.t(cell.label)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 10.sp, maxLines = 1)
                                                }
                                                Text(streamed(cell.value), color = dcs.onSurface, fontFamily = BpMono, fontWeight = FontWeight.SemiBold, fontSize = 11.5.sp)
                                            }
                                        }
                                    }
                                } else if (mr.tip.isNotEmpty()) {
                                    Text(
                                        streamed(mr.tip),
                                        color = dcs.onSurfaceVariant,
                                        fontFamily = BpMono,
                                        fontSize = 10.5.sp,
                                        modifier = Modifier.padding(start = 13.dp, top = 2.dp),
                                    )
                                }
                            }
                        }
                        if (idx < usage.modelRoles.lastIndex) DLine()
                    }
                    if (usage.unpricedNote.isNotEmpty()) {
                        Text(streamed(Tr.t(usage.unpricedNote)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.5.sp, modifier = Modifier.padding(top = 2.dp))
                    }
                    if (usage.lanesNote.isNotEmpty()) {
                        Text(streamed(Tr.t(usage.lanesNote)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.5.sp)
                    }
                }
            }
        } else if (usage.unpricedNote.isNotEmpty()) {
            item {
                UsageCard {
                    Text(streamed(Tr.t(usage.unpricedNote)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.5.sp)
                }
            }
        }

        // 6. Optional Task Budget
        usage.budget?.let { b ->
            item {
                val tone = usagePaletteColor(dark, if (b.reached) "warn" else "accent")
                UsageCard {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        UsageSectionHeader("Task budget")
                        Spacer(Modifier.weight(1f))
                        Text(
                            streamed("${b.spent} / ${Tr.t(b.limit)}"),
                            color = if (b.reached) tone else dcs.onSurface,
                            fontFamily = BpMono,
                            fontWeight = FontWeight.SemiBold,
                            fontSize = 12.sp,
                        )
                    }
                    if (b.limit != "Unlimited") {
                        Box(Modifier.fillMaxWidth().height(5.dp).clip(RoundedCornerShape(2.5.dp)).background(dcs.outlineVariant)) {
                            Box(Modifier.fillMaxHeight().fillMaxWidth(b.frac).background(tone))
                        }
                    }
                    if (b.buttons.isNotEmpty()) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            b.buttons.forEach { btn ->
                                Text(
                                    streamed(Tr.t(btn.label)),
                                    color = dcs.onSurface,
                                    fontFamily = BpUi,
                                    fontSize = 12.sp,
                                    modifier = Modifier
                                        .clip(dShape)
                                        .background(dcs.surfaceContainerHigh)
                                        .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
                                        .clickable { onBudgetAction(btn.action, btn.value) }
                                        .padding(horizontal = 10.dp, vertical = 6.dp),
                                )
                            }
                        }
                    }
                }
            }
        }

        // 7. Account + Actions + Note
        val acts = usage.actions.filter { it.id == "compact" || it.id == "model" }
        if (combo != null || acts.isNotEmpty() || usage.note.isNotEmpty()) {
            item {
                UsageCard {
                    if (combo != null) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(streamed(combo.account), color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp)
                            if (combo.left != null) {
                                Text(streamed(Msg.gpui_combo_left(combo.left)), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.5.sp)
                            }
                        }
                    }
                    if (acts.isNotEmpty()) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            acts.forEach { a ->
                                Text(
                                    streamed(Tr.t(a.label)),
                                    color = dcs.onSurface,
                                    fontFamily = BpUi,
                                    fontWeight = FontWeight.Medium,
                                    fontSize = 12.5.sp,
                                    modifier = Modifier
                                        .clip(dShape)
                                        .background(dcs.surfaceContainerHigh)
                                        .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
                                        .clickable { onAction(a.id) }
                                        .padding(horizontal = 12.dp, vertical = 7.dp),
                                )
                            }
                        }
                    }
                    if (usage.note.isNotEmpty()) {
                        Text(streamed(Tr.t(usage.note)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp)
                    }
                }
            }
        }
    }
}

@Composable
private fun UsageSectionHeader(text: String) {
    Text(
        streamed(Tr.t(text).uppercase()),
        color = dcs.onSurfaceVariant,
        fontFamily = BpMono,
        fontWeight = FontWeight.SemiBold,
        fontSize = 10.5.sp,
        letterSpacing = 0.4.sp,
    )
}

@Composable
private fun UsageCard(content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier
            .fillMaxWidth()
            .clip(dShapeCard)
            .background(dcs.surfaceVariant)
            .border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard)
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
        content = content,
    )
}
