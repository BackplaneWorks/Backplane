package dev.backplane.mobile

import kotlinx.coroutines.flow.first
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

private val SettingsCardShape = RoundedCornerShape(16.dp)
private val SettingsIconShape = RoundedCornerShape(9.dp)
private val SettingsSearchShape = RoundedCornerShape(24.dp)
private val SettingsChoiceTrackShape = RoundedCornerShape(12.dp)
private val SettingsChoicePillShape = RoundedCornerShape(9.dp)
private val SettingsMaxColumnWidth = 680.dp

private fun SettingsSectionId.iconVector(): ImageVector = when (this) {
    SettingsSectionId.GENERAL -> Icons.Default.Tune
    SettingsSectionId.ACCOUNTS -> Icons.Default.People
    SettingsSectionId.ENTERPRISE -> Icons.Default.Business
    SettingsSectionId.NOTIFICATIONS -> Icons.Default.Notifications
    SettingsSectionId.AGENTS -> Icons.Default.Memory
    SettingsSectionId.VOICE -> Icons.Default.GraphicEq
    SettingsSectionId.MACHINES -> Icons.Default.Computer
    SettingsSectionId.EDITORS -> Icons.Default.Build
    SettingsSectionId.LABS -> Icons.Default.Science
    SettingsSectionId.ABOUT -> Icons.Default.Info
}

// Distinct section tints matching iOS SettingsTint (>= 3:1 contrast with white icons).
private fun SettingsSectionId.tintColor(): Color = when (this) {
    SettingsSectionId.GENERAL -> Color(0xFF6A6F78)
    SettingsSectionId.ACCOUNTS -> Color(0xFF1F8F57)
    SettingsSectionId.ENTERPRISE -> Color(0xFF1F6FD1)
    SettingsSectionId.NOTIFICATIONS -> Color(0xFFCF4040)
    SettingsSectionId.AGENTS -> Color(0xFF7A5FD0)
    SettingsSectionId.VOICE -> Color(0xFFBD4785)
    SettingsSectionId.MACHINES -> Color(0xFF1F8F97)
    SettingsSectionId.EDITORS -> Color(0xFFC06318)
    SettingsSectionId.LABS -> Color(0xFF7A5FD0)
    SettingsSectionId.ABOUT -> Color(0xFF6A6F78)
}

@Composable
internal fun SettingsLine(inset: Dp = 16.dp) {
    HorizontalDivider(
        modifier = Modifier.padding(start = inset),
        thickness = 0.5.dp,
        color = dcs.outlineVariant.copy(alpha = 0.55f),
    )
}

// MARK: - Reusable Settings Card & Row Primitives

@Composable
internal fun SettingsCard(
    title: String? = null,
    danger: Boolean = false,
    highlighted: Boolean = false,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val cardBorder = when {
        highlighted -> BorderStroke(1.5.dp, dcs.primary)
        danger -> BorderStroke(1.dp, dcs.error.copy(alpha = 0.35f))
        else -> null
    }
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (!title.isNullOrEmpty()) {
            Text(
                streamed(title),
                color = if (danger) dcs.error else dcs.onSurfaceVariant,
                fontFamily = BpUi,
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(horizontal = 16.dp),
            )
        }
        Column(
            Modifier
                .fillMaxWidth()
                .clip(SettingsCardShape)
                .background(dcs.surfaceContainerLow)
                .then(if (cardBorder != null) Modifier.border(cardBorder, SettingsCardShape) else Modifier),
            content = content,
        )
    }
}

@Composable
internal fun SettingsRow(
    title: String,
    subtitle: String? = null,
    highlighted: Boolean = false,
    modifier: Modifier = Modifier,
    control: @Composable () -> Unit,
) {
    val largeFont = LocalDensity.current.fontScale >= 1.45f
    val rowMod = modifier
        .fillMaxWidth()
        .heightIn(min = 52.dp)
        .background(if (highlighted) dcs.primary.copy(alpha = 0.14f) else Color.Transparent)
        .then(if (highlighted) Modifier.border(BorderStroke(1.5.dp, dcs.primary), RoundedCornerShape(10.dp)) else Modifier)
        .padding(horizontal = 16.dp, vertical = 12.dp)

    if (largeFont) {
        Column(rowMod, verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(streamed(title), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                if (!subtitle.isNullOrEmpty()) {
                    Text(streamed(subtitle), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, lineHeight = 16.sp)
                }
            }
            control()
        }
    } else {
        Row(rowMod, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(streamed(title), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                if (!subtitle.isNullOrEmpty()) {
                    Text(streamed(subtitle), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, lineHeight = 16.sp)
                }
            }
            control()
        }
    }
}

@Composable
internal fun SettingsToggleRow(
    title: String,
    subtitle: String? = null,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    tag: String,
    highlighted: Boolean = false,
    warnTrack: Boolean = false,
    modifier: Modifier = Modifier,
) {
    SettingsRow(
        title = title,
        subtitle = subtitle,
        highlighted = highlighted,
        modifier = modifier
            .toggleable(value = checked, role = Role.Switch, onValueChange = onCheckedChange)
            .testTag(tag),
    ) {
        Switch(
            checked = checked,
            onCheckedChange = null,
            colors = if (warnTrack) {
                SwitchDefaults.colors(checkedTrackColor = dwarn, checkedThumbColor = dcs.surface)
            } else {
                SwitchDefaults.colors()
            },
        )
    }
}

@Composable
internal fun <T> SettingsChoice(
    options: List<Pair<T, String>>,
    selectedValue: T,
    enabled: Boolean = true,
    tagOf: (T) -> String,
    onSelect: (T) -> Unit,
) {
    val largeFont = LocalDensity.current.fontScale >= 1.45f
    if (largeFont) {
        Column(
            Modifier
                .fillMaxWidth()
                .clip(SettingsChoiceTrackShape)
                .background(dcs.surfaceContainerHigh)
                .padding(4.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            options.forEach { (value, label) ->
                val active = value == selectedValue
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 44.dp)
                        .clip(SettingsChoicePillShape)
                        .background(if (active) dcs.primary else Color.Transparent)
                        .semantics { selected = active }
                        .clickable(enabled = enabled, role = Role.RadioButton) { onSelect(value) }
                        .padding(horizontal = 12.dp, vertical = 8.dp)
                        .testTag(tagOf(value)),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        streamed(label),
                        color = if (active) dcs.onPrimary else if (enabled) dcs.onSurface else dfaint,
                        fontFamily = BpUi,
                        fontSize = 14.sp,
                        fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                        modifier = Modifier.weight(1f),
                    )
                    if (active) {
                        Icon(Icons.Default.Check, null, tint = dcs.onPrimary, modifier = Modifier.size(16.dp))
                    }
                }
            }
        }
    } else {
        Row(
            Modifier
                .fillMaxWidth()
                .clip(SettingsChoiceTrackShape)
                .background(dcs.surfaceContainerHigh)
                .padding(3.dp),
            horizontalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            options.forEach { (value, label) ->
                val active = value == selectedValue
                Box(
                    Modifier
                        .weight(1f)
                        .heightIn(min = 40.dp)
                        .clip(SettingsChoicePillShape)
                        .background(if (active) dcs.primary else Color.Transparent)
                        .semantics { selected = active }
                        .clickable(enabled = enabled, role = Role.RadioButton) { onSelect(value) }
                        .padding(horizontal = 6.dp, vertical = 8.dp)
                        .testTag(tagOf(value)),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        streamed(label),
                        color = if (active) dcs.onPrimary else if (enabled) dcs.onSurface else dfaint,
                        fontFamily = BpUi,
                        fontSize = 13.sp,
                        fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
internal fun SettingsBlockRow(
    title: String? = null,
    subtitle: String? = null,
    highlighted: Boolean = false,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier
            .fillMaxWidth()
            .background(if (highlighted) dcs.primary.copy(alpha = 0.14f) else Color.Transparent)
            .then(if (highlighted) Modifier.border(BorderStroke(1.5.dp, dcs.primary), RoundedCornerShape(10.dp)) else Modifier)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (!title.isNullOrEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(streamed(title), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                if (!subtitle.isNullOrEmpty()) {
                    Text(streamed(subtitle), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, lineHeight = 16.sp)
                }
            }
        }
        content()
    }
}

@Composable
internal fun SettingsAdvancedCard(
    title: String,
    count: Int?,
    tag: String,
    isOpen: Boolean,
    highlighted: Boolean = false,
    modifier: Modifier = Modifier,
    onToggle: () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier
            .fillMaxWidth()
            .clip(SettingsCardShape)
            .background(dcs.surfaceContainerLow)
            .then(if (highlighted) Modifier.border(BorderStroke(1.5.dp, dcs.primary), SettingsCardShape) else Modifier),
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .clickable(onClick = onToggle)
                .padding(horizontal = 16.dp)
                .testTag(tag),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                if (isOpen) Icons.Default.ExpandMore else Icons.Default.ChevronRight,
                if (isOpen) Msg.common_hide else Msg.common_show,
                tint = dcs.onSurfaceVariant,
                modifier = Modifier.size(18.dp),
            )
            Text(streamed(title), color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            if (count != null && count > 0) {
                Box(
                    Modifier
                        .clip(RoundedCornerShape(10.dp))
                        .background(dcs.surfaceContainerHigh)
                        .padding(horizontal = 7.dp, vertical = 2.dp),
                ) {
                    Text(streamed("$count"), color = dcs.onSurfaceVariant, fontFamily = BpMono, fontSize = 11.sp)
                }
            }
            Spacer(Modifier.weight(1f))
        }
        if (isOpen) {
            SettingsLine(inset = 16.dp)
            content()
        }
    }
}

private fun currentCapabilities(): SettingsCapabilities = SettingsCapabilities(
    accounts = DataClient.has("accounts"),
    mcpsettings = DataMcp.available,
    approvalcards = DataClient.has("approvalcards"),
    cats = DataClient.has("cats"),
    hasDeletableBots = DataClient.bots.any { it.delete || it.mode.isNotEmpty() },
    voice = DataVoice.available,
    ring = DataRing.available,
    machines = DataMachines.available,
    devices = DataDevices.available,
    hasHome = DataClient.home != null,
    browserstart = DataBrowserStart.available,
    notifysettings = DataNotify.available,
    push = DataClient.has("push"),
    editors = DataClient.conn == DataClient.Conn.ONLINE,
    sandbox = DataClient.has("sandbox"),
)

// MARK: - Settings Index Screen

@Composable
internal fun SettingsIndexScreen(
    back: () -> Unit,
    openSection: (SettingsSectionId, String?) -> Unit,
    openAccounts: () -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val cap = currentCapabilities()
    val groups = remember(cap) { SettingsCatalog.groupedSections(cap) }
    val entries = remember(cap) { SettingsCatalog.searchEntries(cap) }
    val hits = remember(query, entries) { SettingsCatalog.search(query, entries) }
    val scroll = rememberScrollState()

    Column(Modifier.fillMaxSize().background(dcs.background)) {
        DBar(Msg.palette_settings, back)
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        Column(
            Modifier
                .widthIn(max = SettingsMaxColumnWidth)
                .fillMaxSize()
                .verticalScroll(scroll)
                .padding(horizontal = 16.dp, vertical = 14.dp)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            // Tonal pill search bar
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clip(SettingsSearchShape)
                    .background(dcs.surfaceContainerHigh)
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Default.Search, null, tint = dcs.onSurfaceVariant, modifier = Modifier.size(20.dp))
                Box(Modifier.weight(1f)) {
                    if (query.isEmpty()) {
                        Text(Msg.settings_search, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    BasicTextField(
                        value = query,
                        onValueChange = { query = it },
                        singleLine = true,
                        textStyle = TextStyle(color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp),
                        cursorBrush = SolidColor(dcs.primary),
                        modifier = Modifier.fillMaxWidth().testTag("settings.search"),
                    )
                }
                if (query.isNotEmpty()) {
                    IconButton(onClick = { query = "" }, modifier = Modifier.size(32.dp)) {
                        Icon(Icons.Default.Close, Msg.common_clear, tint = dcs.onSurfaceVariant, modifier = Modifier.size(18.dp))
                    }
                }
            }

            if (query.trim().isNotEmpty()) {
                if (hits.isEmpty()) {
                    Column(
                        Modifier.fillMaxWidth().padding(vertical = 28.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(Msg.gpui_no_matches, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                    }
                } else {
                    SettingsCard {
                        hits.forEachIndexed { idx, hit ->
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 56.dp)
                                    .clickable {
                                        if (hit.entry.section == SettingsSectionId.ACCOUNTS) openAccounts()
                                        else openSection(hit.entry.section, hit.entry.rowId)
                                    }
                                    .padding(horizontal = 16.dp, vertical = 12.dp)
                                    .testTag("settings.found.${hit.id}"),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Box(
                                    Modifier.size(30.dp).clip(SettingsIconShape).background(hit.entry.section.tintColor()),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(hit.entry.section.iconVector(), null, tint = Color.White, modifier = Modifier.size(17.dp))
                                }
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(streamed(Tr.t(hit.entry.title)), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                    if (hit.matchedKeyword != null) {
                                        Text(streamed(Msg.gpui_settings_matches(hit.matchedKeyword)), color = dcs.primary, fontFamily = BpMono, fontSize = 11.sp)
                                    } else if (hit.entry.subtitle.isNotEmpty()) {
                                        Text(streamed(Tr.t(hit.entry.subtitle)), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                                Text(streamed(Tr.t(hit.entry.section.navLabel)), color = dfaint, fontFamily = BpMono, fontSize = 11.sp, maxLines = 1)
                                Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(16.dp))
                            }
                            if (idx < hits.lastIndex) SettingsLine(inset = 58.dp)
                        }
                    }
                }
            } else {
                // Connected hub summary card
                val hubName = DataClient.usingKey?.let { DataClient.hubLabel(it) } ?: Msg.ios_notpaired
                val dotColor = when (DataClient.conn) {
                    DataClient.Conn.ONLINE -> dok
                    DataClient.Conn.CONNECTING -> dwarn
                    else -> dcs.error
                }
                val connWord = when (DataClient.conn) {
                    DataClient.Conn.ONLINE -> Msg.android_online
                    DataClient.Conn.CONNECTING -> Msg.android_connecting_word
                    else -> Msg.android_offline_word
                }
                SettingsCard {
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = 60.dp)
                            .clickable { openSection(SettingsSectionId.ENTERPRISE, "hubs") }
                            .padding(horizontal = 16.dp, vertical = 12.dp)
                            .testTag("settings.hub.banner"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Box(
                            Modifier.size(36.dp).clip(CircleShape).background(dotColor.copy(alpha = 0.14f)),
                            contentAlignment = Alignment.Center,
                        ) {
                            Box(Modifier.size(10.dp).clip(CircleShape).background(dotColor))
                        }
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(streamed(hubName), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(streamed(connWord), color = if (DataClient.conn == DataClient.Conn.OFFLINE) dcs.error else dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, maxLines = 1)
                        }
                        Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(18.dp))
                    }
                }

                groups.forEach { group ->
                    SettingsCard {
                        group.forEachIndexed { idx, section ->
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 56.dp)
                                    .clickable {
                                        if (section == SettingsSectionId.ACCOUNTS) openAccounts()
                                        else openSection(section, null)
                                    }
                                    .padding(horizontal = 16.dp, vertical = 11.dp)
                                    .testTag(section.testTag),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Box(
                                    Modifier.size(32.dp).clip(SettingsIconShape).background(section.tintColor()),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(section.iconVector(), null, tint = Color.White, modifier = Modifier.size(18.dp))
                                }
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(streamed(Tr.t(section.navLabel)), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                    SettingsSectionSummary(section)
                                }
                                SettingsSectionValue(section)
                                Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(18.dp))
                            }
                            if (idx < group.lastIndex) SettingsLine(inset = 60.dp)
                        }
                    }
                }
                Text(
                    streamed(Msg.ios_version(BuildConfig.VERSION_NAME, BuildConfig.VERSION_CODE)),
                    color = dfaint,
                    fontFamily = BpMono,
                    fontSize = 11.sp,
                    modifier = Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 12.dp).wrapContentWidth(Alignment.CenterHorizontally),
                )
            }
        }
        }
    }
}

@Composable
private fun SettingsSectionValue(section: SettingsSectionId) {
    val value = when (section) {
        SettingsSectionId.GENERAL -> when (AppSettings.appearance) {
            "light" -> Msg.settings_theme_light
            "dark" -> Msg.settings_theme_dark
            else -> Msg.native_settings_system
        }
        SettingsSectionId.NOTIFICATIONS -> if (AppSettings.alertsOn()) Msg.ios_settings_alerts_on else Msg.ios_settings_alerts_off
        else -> null
    }
    if (!value.isNullOrEmpty()) {
        Text(
            streamed(value),
            color = dcs.onSurfaceVariant,
            fontFamily = BpUi,
            fontSize = 13.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun SettingsSectionSummary(section: SettingsSectionId) {
    when (section) {
        SettingsSectionId.ENTERPRISE -> {
            val hubName = DataClient.usingKey?.let { DataClient.hubLabel(it) } ?: Msg.ios_notpaired
            val dotColor = when (DataClient.conn) {
                DataClient.Conn.ONLINE -> dok
                DataClient.Conn.CONNECTING -> dwarn
                else -> dcs.error
            }
            val connWord = when (DataClient.conn) {
                DataClient.Conn.ONLINE -> Msg.android_online
                DataClient.Conn.CONNECTING -> Msg.android_connecting_word
                else -> Msg.android_offline_word
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                Box(Modifier.size(6.dp).clip(CircleShape).background(dotColor))
                Text(streamed("$hubName · $connWord"), color = dfaint, fontFamily = BpUi, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        else -> {}
    }
}

// MARK: - Settings Sub-Page Screen

@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
internal fun SettingsSubScreen(
    section: SettingsSectionId,
    highlightRow: String?,
    back: () -> Unit,
    home: () -> Unit,
    hub: () -> Unit,
    mcp: () -> Unit,
    improve: () -> Unit,
) {
    val scroll = rememberScrollState()
    var activeHighlight by remember(section, highlightRow) { mutableStateOf(highlightRow) }
    var forgetKey by remember { mutableStateOf<String?>(null) }
    var enterpriseAdvOpen by rememberSaveable { mutableStateOf(highlightRow == "diagnostics") }
    var aboutAdvOpen by rememberSaveable { mutableStateOf(highlightRow == "diagnostics") }
    val anchors = remember(section) { mutableMapOf<String, BringIntoViewRequester>() }

    fun anchorMod(rowId: String): Modifier {
        val req = anchors.getOrPut(rowId) { BringIntoViewRequester() }
        return Modifier.bringIntoViewRequester(req)
    }

    LaunchedEffect(section, highlightRow) {
        if (!highlightRow.isNullOrEmpty()) {
            if (highlightRow == "diagnostics") {
                enterpriseAdvOpen = true
                aboutAdvOpen = true
            }
            delay(160)
            anchors[highlightRow]?.bringIntoView()
            delay(2800)
            if (activeHighlight == highlightRow) activeHighlight = null
        }
    }

    fun isLit(rowId: String) = activeHighlight == rowId

    Column(Modifier.fillMaxSize().background(dcs.background)) {
        DBar(Tr.t(section.pageHeader), back)
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
        Column(
            Modifier
                .widthIn(max = SettingsMaxColumnWidth)
                .fillMaxSize()
                .verticalScroll(scroll)
                .padding(horizontal = 16.dp, vertical = 14.dp)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            when (section) {
                SettingsSectionId.GENERAL -> {
                    SettingsCard(Msg.settings_privacy) {
                        SettingsToggleRow(
                            title = Msg.gpui_streamer_mode,
                            subtitle = Msg.mobile_streamer_note + "\n" + Msg.android_streamer_clipboard,
                            checked = DataClient.streamer,
                            onCheckedChange = DataClient::setStreamer,
                            tag = "settings.streamer",
                            warnTrack = true,
                        )
                    }
                    SettingsCard(Msg.settings_appearance) {
                        SettingsBlockRow(Msg.settings_theme, highlighted = isLit("theme"), modifier = anchorMod("theme")) {
                            SettingsChoice(
                                options = listOf("system" to Msg.native_settings_system, "light" to Msg.settings_theme_light, "dark" to Msg.settings_theme_dark),
                                selectedValue = AppSettings.appearance,
                                tagOf = { "settings.appearance.$it" },
                            ) { AppSettings.putAppearance(it) }
                        }
                        SettingsLine()
                        SettingsBlockRow(Msg.settings_lang, highlighted = isLit("language"), modifier = anchorMod("language")) {
                            SettingsChoice(
                                options = listOf("auto" to Msg.settings_lang_auto, "en" to Msg.settings_lang_en, "ja" to Msg.settings_lang_ja, "es" to Msg.settings_lang_es),
                                selectedValue = AppSettings.lang,
                                tagOf = { "settings.lang.$it" },
                            ) { AppSettings.putLang(it); DataClient.channels() }
                        }
                        SettingsLine()
                        SettingsBlockRow(Msg.settings_textsize, highlighted = isLit("textsize"), modifier = anchorMod("textsize")) {
                            SettingsChoice(
                                options = listOf("system" to Msg.native_settings_system, "s" to "S", "m" to "M", "l" to "L", "xl" to "XL"),
                                selectedValue = AppSettings.textSize,
                                tagOf = { "settings.textsize.$it" },
                            ) { AppSettings.putTextSize(it) }
                        }
                    }

                    SettingsCard(Msg.android_viewerbg, modifier = anchorMod("viewerbg")) {
                        SettingsBlockRow(highlighted = isLit("viewerbg")) {
                            ViewerBgSettingsContent()
                        }
                    }

                    if (!DataClient.streamer && DataBrowserStart.available) {
                        Box(anchorMod("browser")) {
                            BrowserStartSettings(highlighted = isLit("browser"))
                        }
                    }
                }

                SettingsSectionId.ENTERPRISE -> {
                    val keys = DataClient.links.mapNotNull { Pairing.key(it) }
                    SettingsCard(Msg.native_settings_hubs, modifier = anchorMod("hubs")) {
                        if (keys.isEmpty()) {
                            SettingsBlockRow(Msg.ios_notpaired, highlighted = isLit("hubs")) {}
                        } else {
                            keys.forEachIndexed { i, k ->
                                val on = k == DataClient.usingKey
                                SettingsRow(
                                    title = DataClient.hubLabel(k),
                                    subtitle = if (k == DataClient.homeKey) Msg.native_hub_home else if (i == 0 && DataClient.onHome) Msg.native_hub_unreachable else null,
                                    highlighted = isLit("hubs") && i == 0,
                                ) {
                                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                        if (on) {
                                            StatusPill(
                                                when (DataClient.conn) {
                                                    DataClient.Conn.ONLINE -> StatusPillModel(PillKind.DONE, Msg.android_online, PillTone.OK)
                                                    DataClient.Conn.CONNECTING -> StatusPillModel(PillKind.WAITING, Msg.android_connecting_word, PillTone.WAIT)
                                                    else -> StatusPillModel(PillKind.FAILED, Msg.android_offline_word, PillTone.BAD_OUTLINE)
                                                },
                                                Modifier.testTag("settings.hub.state.$k"),
                                            )
                                        } else if (i > 0) {
                                            DBtn(Msg.android_hub_use, false, small = true, modifier = Modifier.testTag("settings.hub.use.$k")) { DataClient.useHub(k); home() }
                                        }
                                    }
                                }
                                if (i < keys.lastIndex) DLine()
                            }
                        }
                        if (DataClient.conn == DataClient.Conn.OFFLINE && DataClient.failure.isNotEmpty()) {
                            DLine()
                            Row(
                                Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Text(
                                    streamed(SettingsCopy.cleanOfflineError(DataClient.failure)),
                                    color = dcs.error,
                                    fontFamily = BpUi,
                                    fontSize = 13.sp,
                                    lineHeight = 17.sp,
                                    modifier = Modifier.weight(1f),
                                )
                                DBtn(Msg.ios_reconnect, false, small = true) { DataClient.connect() }
                            }
                        }
                        DLine()
                        FlowRow(
                            Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            DBtn(Msg.android_hub_add, true, small = true, modifier = Modifier.testTag("settings.hub.add")) { DataClient.pairingError = ""; DataClient.adding = true }
                        }
                    }

                    Box(anchorMod("enterprise")) {
                        EnterpriseCard(inSettings = true, onConnected = home)
                    }

                    SettingsAdvancedCard(
                        title = Msg.mobile_settings_advanced,
                        count = 2,
                        tag = "settings.enterprise.adv",
                        isOpen = enterpriseAdvOpen,
                        highlighted = isLit("diagnostics"),
                        modifier = anchorMod("diagnostics"),
                        onToggle = { enterpriseAdvOpen = !enterpriseAdvOpen },
                    ) {
                        SettingsRow(
                            title = Msg.android_hub,
                            subtitle = DataClient.usingKey?.let { DataClient.hubLabel(it) } ?: Msg.ios_notpaired,
                            highlighted = isLit("diagnostics"),
                        ) {
                            DBtn(Msg.mobile_plan_details, false, small = true, modifier = Modifier.testTag("settings.hub"), onClick = hub)
                        }
                        DLine()
                        SettingsRow(Msg.native_settings_hubs) {
                            DMono("${keys.size}", dcs.onSurfaceVariant, 12)
                        }
                    }

                    if (keys.isNotEmpty()) {
                        SettingsCard(Msg.delivery_action_remove, danger = true, modifier = anchorMod("forget")) {
                            keys.forEachIndexed { i, k ->
                                SettingsRow(
                                    title = DataClient.hubLabel(k),
                                    highlighted = isLit("forget") && i == 0,
                                ) {
                                    DBtn(Msg.bots_memory_forget, false, small = true, danger = true, modifier = Modifier.testTag("settings.hub.forget.$k")) { forgetKey = k }
                                }
                                if (i < keys.lastIndex) DLine()
                            }
                        }
                    }
                }

                SettingsSectionId.NOTIFICATIONS -> {
                    var alerts by remember { mutableStateOf(AppSettings.alertsOn()) }
                    var haptics by remember { mutableStateOf(AppSettings.haptics) }

                    SettingsCard(Msg.push_ui_scope_phone) {
                        SettingsToggleRow(
                            title = Msg.ios_settings_alerts,
                            checked = alerts,
                            onCheckedChange = { v -> alerts = v; AppSettings.putAlerts(v) },
                            tag = "settings.alerts",
                            highlighted = isLit("alerts"),
                            modifier = anchorMod("alerts"),
                        )
                        SettingsLine()
                        SettingsToggleRow(
                            title = Msg.native_settings_haptics,
                            checked = haptics,
                            onCheckedChange = { v -> haptics = v; AppSettings.putHaptics(v) },
                            tag = "settings.haptics",
                            highlighted = isLit("haptics"),
                            modifier = anchorMod("haptics"),
                        )
                    }

                    if (DataClient.has("push") && !DataNotify.available) {
                        val quietOn = DataClient.quiet.isNotEmpty() && DataClient.quiet != "off"
                        SettingsCard(Msg.android_quiet_head, modifier = anchorMod("quiet")) {
                            SettingsToggleRow(
                                title = Msg.android_quiet_head,
                                subtitle = if (quietOn) DataClient.quiet else null,
                                checked = quietOn,
                                onCheckedChange = { on -> DataClient.putQuiet(if (on) "22:00-07:00" else "off") },
                                tag = "settings.quiet",
                                highlighted = isLit("quiet"),
                            )
                            SettingsLine()
                            SettingsToggleRow(
                                title = Msg.android_urgent_head,
                                checked = DataClient.quietUrgent,
                                onCheckedChange = { DataClient.putQuietUrgent(it) },
                                tag = "settings.urgent",
                            )
                        }
                    }
                    if (DataNotify.available) {
                        DMono(Msg.push_ui_scope_all.uppercase(), dfaint, 11, modifier = Modifier.padding(horizontal = 4.dp))
                        Box(anchorMod("rules").then(anchorMod("quiet"))) {
                            NotifySettings(highlighted = isLit("rules") || isLit("quiet"))
                        }
                    }
                }

                SettingsSectionId.AGENTS -> {
                    FocusSettingsCard()
                    val hasAssistant = DataClient.has("cats") && DataClient.bots.any { it.uber }
                    if (hasAssistant) {
                        SettingsCard(Msg.gpui_f_group_agents, modifier = anchorMod("assistant")) {
                            SettingsBlockRow(highlighted = isLit("assistant")) {
                                UberSettings()
                            }
                        }
                    }
                    if (DataClient.bots.any { it.delete || it.mode.isNotEmpty() }) {
                        SettingsCard(Msg.bots_settings_head, modifier = anchorMod("bots")) {
                            SettingsBlockRow(highlighted = isLit("bots")) {
                                BotsSettings()
                            }
                        }
                    }
                    if (DataMcp.available) {
                        SettingsCard(highlighted = isLit("mcp"), modifier = anchorMod("mcp")) {
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .clickable(onClick = mcp)
                                    .padding(horizontal = 14.dp, vertical = 12.dp)
                                    .testTag("settings.mcp"),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Box(
                                    Modifier.size(30.dp).clip(SettingsIconShape).background(dcs.surfaceVariant),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(Icons.Default.Extension, null, tint = dcs.primary, modifier = Modifier.size(16.dp))
                                }
                                Text(Msg.android_mcp, Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(18.dp))
                            }
                        }
                    }
                    if (DataClient.has("sandbox")) {
                        SettingsCard(Tr.t("Sandbox"), modifier = anchorMod("sandbox")) {
                            SettingsBlockRow(highlighted = isLit("sandbox")) {
                                key(DataClient.usingKey, DataClient.conn) { SandboxSettingsContent() }
                            }
                        }
                    }
                    if (DataClient.has("approvalcards")) {
                        SettingsCard(Msg.approval_grants_head, modifier = anchorMod("permissions")) {
                            SettingsBlockRow(highlighted = isLit("permissions")) {
                                key(DataClient.usingKey, DataClient.conn) { PermissionsSettingsContent() }
                            }
                        }
                    }
                    Text(
                        Msg.settings_skills_managed_title,
                        color = dcs.onSurfaceVariant,
                        fontFamily = BpUi,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        modifier = Modifier.padding(horizontal = 4.dp),
                    )
                }

                SettingsSectionId.VOICE -> {
                    if (DataVoice.available) {
                        Box(anchorMod("dictation").then(anchorMod("voice-adv"))) {
                            VoiceSettings(highlightRow = activeHighlight)
                        }
                    }
                    if (DataRing.available) {
                        SettingsCard(Msg.ring_ring, modifier = anchorMod("ring")) {
                            SettingsBlockRow(highlighted = isLit("ring")) {
                                RingSettings()
                            }
                        }
                    }
                }

                SettingsSectionId.MACHINES -> {
                    val machinesHasSelf = DataMachines.available && DataMachines.rows.any {
                        val l = it.optString("label").lowercase()
                        l.contains("this computer") || l.contains("home")
                    }
                    if (!machinesHasSelf) {
                        DataClient.home?.let { h ->
                            SettingsCard(Msg.home_machine, modifier = anchorMod("home")) {
                                SettingsBlockRow(highlighted = isLit("home")) {
                                    val whereText = when (h.kind) {
                                        "local" -> "${h.name.ifEmpty { "This machine" }} (this machine)"
                                        "boat" -> "${h.name.ifEmpty { "Cloud VM" }} (Cloud VM)"
                                        else -> h.name.ifEmpty { "Linked machine" }
                                    }
                                    Text(streamed(DataClient.presence?.whereText ?: whereText), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                                    (DataClient.presence?.let { it.line() } ?: h.takeIf { DataClient.presence == null }?.awayLine())?.let { (line, isErr) ->
                                        DMono(line, if (isErr) dcs.error else dcs.onSurfaceVariant, 12, lines = 8)
                                        (DataClient.presence?.moveProgress ?: h.moving?.progress)?.let { prog ->
                                            Box(Modifier.fillMaxWidth().height(3.dp).background(dcs.outlineVariant)) {
                                                Box(Modifier.fillMaxWidth(prog).fillMaxHeight().background(dcs.primary))
                                            }
                                        }
                                    }
                                    DataClient.fleet?.line()?.let { (line, attention) ->
                                        DMono(line, if (attention) dcs.tertiary else dcs.onSurfaceVariant, 12, Modifier.testTag("settings.home.fleet"), lines = 4)
                                    }
                                    val pr = DataClient.presence
                                    if (DataClient.presenceStale) {
                                        DMono(Msg.presence_stale, dcs.onSurfaceVariant, 12, Modifier.testTag("settings.home.stale"), lines = 4)
                                    }
                                    val movedBelow = DataMachines.available && PageRow.offers(SettingsNav.split(DataMachines.rows, SettingsNav.debugAdv).first, "machine-home")
                                    if ((pr?.offers("move_here") ?: h.canMoveHere) && !movedBelow) {
                                        DBtn(if (pr != null) Msg.presence_act_move_here(pr.name) else Msg.home_move_here, true, small = true, modifier = Modifier.testTag("settings.home.move")) {
                                            DataClient.moveHomeHere()
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if (DataMachines.available) Box(anchorMod("machines").then(anchorMod("home"))) { MachinesSettings(highlighted = isLit("machines") || isLit("home")) }
                    if (DataDevices.available) Box(anchorMod("devices")) { DevicesSettings() }
                }

                SettingsSectionId.ABOUT -> {
                    SettingsCard(Msg.android_updates_head, modifier = anchorMod("updates")) {
                        SettingsBlockRow(highlighted = isLit("updates")) {
                            UpdateSectionContent()
                        }
                    }

                    SettingsCard(highlighted = isLit("improvements"), modifier = anchorMod("improvements")) {
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .clickable(onClick = improve)
                                .padding(horizontal = 14.dp, vertical = 12.dp)
                                .testTag("settings.improve"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Box(
                                Modifier.size(30.dp).clip(SettingsIconShape).background(dcs.surfaceVariant),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(Icons.Default.Lightbulb, null, tint = dcs.primary, modifier = Modifier.size(16.dp))
                            }
                            Text(Msg.android_improve, Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
                            Icon(Icons.Default.ChevronRight, null, tint = dfaint, modifier = Modifier.size(18.dp))
                        }
                    }

                    SettingsAdvancedCard(
                        title = Msg.mobile_settings_advanced,
                        count = 2,
                        tag = "settings.about.adv",
                        isOpen = aboutAdvOpen,
                        highlighted = isLit("diagnostics"),
                        modifier = anchorMod("diagnostics"),
                        onToggle = { aboutAdvOpen = !aboutAdvOpen },
                    ) {
                        SettingsRow(
                            title = Msg.bots_tab_status,
                            subtitle = DataClient.usingKey?.let { DataClient.hubLabel(it) } ?: Msg.ios_notpaired,
                            highlighted = isLit("diagnostics"),
                        ) {
                            DMono(DataClient.conn.name.lowercase(), dcs.onSurfaceVariant, 12)
                        }
                        DLine()
                        SettingsRow(Msg.native_settings_hubs) {
                            DMono("${DataClient.links.size}", dcs.onSurfaceVariant, 12)
                        }
                    }

                    SettingsCard(Msg.delivery_action_remove, danger = true, modifier = anchorMod("unpair")) {
                        SettingsRow(
                            title = Msg.android_unpair,
                            highlighted = isLit("unpair"),
                        ) {
                            DBtn(Msg.native_pair_unpair, false, small = true, danger = true, modifier = Modifier.testTag("settings.unpair")) {
                                DataClient.unpair()
                                home()
                            }
                        }
                    }
                }

                SettingsSectionId.LABS -> {
                    var supported by remember { mutableStateOf(false) }
                    var enabled by remember { mutableStateOf(false) }
                    var saving by remember { mutableStateOf(false) }
                    var note by remember { mutableStateOf("Loading…") }
                    var blood by remember { mutableStateOf<BloodOffer?>(null) }
                    var bloodBusy by remember { mutableStateOf(false) }
                    var bloodError by remember { mutableStateOf("") }
                    var bloodConfirm by remember { mutableStateOf<BloodAction.Install?>(null) }
                    var bloodPending by remember { mutableStateOf(BloodPending.NONE) }
                    var bloodPollEpoch by remember { mutableStateOf(0) }
                    val detail = Msg.mobile_kicad_code_detail
                    val scope = rememberCoroutineScope()
                    suspend fun reloadLabs(pending: BloodPending = bloodPending, elapsedMs: Long = 0L): BloodRowState? {
                        var state: BloodRowState? = null
                        runCatching { DataClient.labsConfig() }.onSuccess { cfg ->
                            supported = cfg.kicadCodeSupported
                            enabled = cfg.kicadCode
                            note = if (cfg.kicadCodeSupported) detail else Msg.mobile_kicad_code_linux
                            val s = reconcileBloodOffer(blood, cfg.blood, pending, elapsedMs)
                            blood = s.shown
                            if (s.settled && pending != BloodPending.NONE) {
                                bloodPending = BloodPending.NONE
                                bloodBusy = false
                            }
                            state = s
                        }.onFailure { note = it.message ?: Msg.mobile_kicad_code_load }
                        return state
                    }
                    LaunchedEffect(DataClient.conn) {
                        supported = false
                        reloadLabs(bloodPending, 0L)
                    }
                    LaunchedEffect(bloodPending, bloodPollEpoch, bloodNeedsPoll(blood)) {
                        val activePending = bloodPending
                        if (activePending == BloodPending.NONE && !bloodNeedsPoll(blood)) return@LaunchedEffect
                        var gapStartMs = android.os.SystemClock.elapsedRealtime()
                        var nextDelay = if (blood?.running == true) BLOOD_POLL_SLOW_MS else BLOOD_POLL_FAST_MS
                        while (true) {
                            kotlinx.coroutines.delay(nextDelay)
                            val elapsed = android.os.SystemClock.elapsedRealtime() - gapStartMs
                            val s = reloadLabs(activePending, elapsed)
                            if (s == null) {
                                if (elapsed >= BLOOD_WAIT_TIMEOUT_MS) {
                                    bloodPending = BloodPending.NONE
                                    bloodBusy = false
                                    break
                                }
                                nextDelay = BLOOD_POLL_SLOW_MS
                                continue
                            }
                            if (s.shown?.running == true) {
                                gapStartMs = android.os.SystemClock.elapsedRealtime()
                            }
                            if (!s.keepPolling) break
                            nextDelay = s.nextDelayMs
                        }
                    }
                    blood?.let { offer ->
                        val act = bloodAction(offer)
                        val title = offer.label.ifBlank { Msg.settings_kicad_blood_label }
                        val sub = bloodError.ifBlank { offer.note }
                        val disabled = bloodBusy || bloodPending != BloodPending.NONE
                        SettingsCard(modifier = anchorMod("kicad-blood")) {
                            SettingsBlockRow(title, sub, highlighted = isLit("kicad-blood")) {
                                if (act != null) {
                                    val btnLabel = when (act) {
                                        is BloodAction.Engine -> when {
                                            act.engine == "auto" -> Msg.settings_kicad_blood_use
                                            act.engine == "legacy" && act.label.startsWith("Go back to ") ->
                                                Msg.settings_kicad_blood_back(act.label.removePrefix("Go back to "))
                                            else -> act.label
                                        }
                                        is BloodAction.Install -> act.label
                                    }
                                    Button(
                                        onClick = {
                                            if (disabled) return@Button
                                            when (act) {
                                                is BloodAction.Install -> bloodConfirm = act
                                                is BloodAction.Engine -> {
                                                    bloodBusy = true; bloodError = ""
                                                    val nextPending = if (act.engine == "legacy") BloodPending.SWITCH_TO_LEGACY else BloodPending.SWITCH_TO_BLOOD
                                                    scope.launch {
                                                        val res = runCatching { DataClient.setKicadEngine(act.engine) }
                                                        if (res.isSuccess) {
                                                            bloodPending = nextPending
                                                            bloodPollEpoch += 1
                                                            val s = reloadLabs(nextPending, 0L)
                                                            if (s?.settled == true) bloodBusy = false
                                                        } else {
                                                            bloodError = res.exceptionOrNull()?.message ?: ""
                                                            reloadLabs(BloodPending.NONE, 0L)
                                                            bloodBusy = false
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        enabled = !disabled,
                                        modifier = Modifier.testTag("kicad.blood.action"),
                                    ) { Text(btnLabel) }
                                }
                            }
                        }
                    }
                    bloodConfirm?.let { pending ->
                        AlertDialog(
                            onDismissRequest = { bloodConfirm = null },
                            title = { Text(Msg.settings_kicad_blood_try_ask) },
                            text = { Text("${pending.confirmNote}\n\n${Msg.settings_kicad_blood_hub_note}") },
                            confirmButton = {
                                TextButton(onClick = {
                                    bloodConfirm = null
                                    if (bloodBusy || bloodPending != BloodPending.NONE) return@TextButton
                                    bloodBusy = true; bloodError = ""
                                    scope.launch {
                                        val res = runCatching { DataClient.installBlood(pending.version) }
                                        if (res.isSuccess) {
                                            bloodPending = BloodPending.INSTALL
                                            bloodPollEpoch += 1
                                            val s = reloadLabs(BloodPending.INSTALL, 0L)
                                            if (s?.settled == true) bloodBusy = false
                                        } else {
                                            bloodError = res.exceptionOrNull()?.message ?: ""
                                            reloadLabs(BloodPending.NONE, 0L)
                                            bloodBusy = false
                                        }
                                    }
                                }) { Text(pending.confirmLabel) }
                            },
                            dismissButton = {
                                TextButton(onClick = { bloodConfirm = null }) { Text(Msg.common_cancel) }
                            },
                        )
                    }
                    SettingsCard(modifier = anchorMod("kicad-code")) {
                        SettingsBlockRow(Msg.mobile_kicad_code_title, note, highlighted = isLit("kicad-code")) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                Badge { Text(Msg.settings_channel_beta) }
                                Spacer(Modifier.weight(1f))
                                Switch(checked = enabled, enabled = supported && !saving, onCheckedChange = { next ->
                                    saving = true
                                    scope.launch {
                                        runCatching { DataClient.setKicadCode(next) }.onSuccess {
                                            enabled = next
                                            note = detail
                                        }.onFailure { note = it.message ?: Msg.mobile_kicad_code_save }
                                        saving = false
                                    }
                                })
                            }
                        }
                    }
                }
                SettingsSectionId.EDITORS -> {
                    var edaBackend by remember { mutableStateOf("auto") }
                    var tscircuitCli by remember { mutableStateOf("") }
                    var edaSaving by remember { mutableStateOf(false) }
                    var edaError by remember { mutableStateOf("") }
                    val edaScope = rememberCoroutineScope()
                    suspend fun loadEditors() {
                        runCatching { DataClient.editorsConfig() }.onSuccess { cfg ->
                            edaBackend = cfg.edaBackend
                            tscircuitCli = cfg.tscircuitCli
                        }
                    }
                    LaunchedEffect(DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE) loadEditors() }
                    SettingsCard(Msg.eda_backend, modifier = anchorMod("eda-backend")) {
                        SettingsBlockRow(
                            title = Msg.eda_backend,
                            highlighted = isLit("eda-backend"),
                        ) {
                            SettingsChoice(
                                options = listOf("auto" to Msg.eda_auto, "kicad" to "KiCad", "tscircuit" to "tscircuit"),
                                selectedValue = edaBackend,
                                enabled = !edaSaving,
                                tagOf = { "settings.eda.$it" },
                            ) { value ->
                                if (edaBackend != value && !edaSaving) {
                                    edaSaving = true; edaError = ""
                                    edaScope.launch {
                                        // the choice is shown once the hub has it; a refusal is said, and what the hub holds is read again
                                        runCatching { DataClient.setEdaBackend(value) }.onSuccess { edaBackend = value }.onFailure { edaError = it.message ?: ""; loadEditors() }
                                        edaSaving = false
                                    }
                                }
                            }
                            if (edaError.isNotEmpty()) DMono(Tr.t(edaError), dcs.error, 12, lines = 3, modifier = Modifier.testTag("settings.eda.error"))
                        }
                        SettingsLine()
                        SettingsRow("tscircuit CLI") {
                            DMono(tscircuitCli.ifEmpty { "…" }, dcs.onSurfaceVariant, 12, lines = 2)
                        }
                    }
                }

                SettingsSectionId.ACCOUNTS -> {}
            }
        }
        }
    }

    forgetKey?.let { k ->
        AlertDialog(
            shape = dShapeDialog,
            onDismissRequest = { forgetKey = null },
            title = { Text(streamed(Msg.android_hub_forget_ask(k))) },
            text = { Text(Msg.android_hub_forget_note) },
            confirmButton = {
                TextButton({
                    forgetKey = null
                    DataClient.forgetHub(k)
                    if (DataClient.link == null) home()
                }) { Text(Msg.bots_memory_forget) }
            },
            dismissButton = { TextButton({ forgetKey = null }) { Text(Msg.common_cancel) } },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ViewerBgSettingsContent() {
    SettingsChoice(
        options = listOf(
            "auto" to Msg.android_viewerbg_auto,
            "light" to Msg.android_viewerbg_light,
            "dark" to Msg.android_viewerbg_dark,
            "custom" to Msg.android_viewerbg_custom,
        ),
        selectedValue = AppSettings.viewerBg,
        tagOf = { "settings.viewerbg.$it" },
    ) { AppSettings.putViewerBg(it) }
    if (AppSettings.viewerBg == "custom") {
        val custom = ViewerBg.parse(AppSettings.viewerBgCustom)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            ViewerBg.SWATCHES.forEach { c ->
                val on = AppSettings.viewerBg == "custom" && custom == c
                Box(
                    Modifier
                        .size(30.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .background(Color(0xFF000000.toInt() or c))
                        .border(BorderStroke(if (on) 2.dp else 1.dp, if (on) dcs.primary else dcs.outlineVariant), RoundedCornerShape(6.dp))
                        .clickable { AppSettings.putViewerBgCustom(ViewerBg.hex(c)) }
                        .testTag("settings.viewerbg.swatch.${ViewerBg.hex(c).drop(1)}"),
                )
            }
        }
        var typed by remember { mutableStateOf(AppSettings.viewerBgCustom) }
        LaunchedEffect(AppSettings.viewerBgCustom) { if (ViewerBg.parse(typed) != custom) typed = AppSettings.viewerBgCustom }
        val (top, bottom) = viewerBackdrop()
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(
                Modifier
                    .size(56.dp, 30.dp)
                    .clip(RoundedCornerShape(6.dp))
                    .background(androidx.compose.ui.graphics.Brush.verticalGradient(listOf(Color(0xFF000000.toInt() or top), Color(0xFF000000.toInt() or bottom))))
                    .border(BorderStroke(1.dp, dcs.outlineVariant), RoundedCornerShape(6.dp))
                    .testTag("settings.viewerbg.preview"),
            )
            DField(
                typed,
                { v -> typed = v.take(7); if (v.trim().removePrefix("#").length == 6 && ViewerBg.parse(v) != null) AppSettings.putViewerBgCustom(v) },
                Msg.android_viewerbg_hex,
                Modifier.width(120.dp).testTag("settings.viewerbg.hex"),
                mono = true,
            )
        }
    }
}

// A delayed effect can wake while the activity and its composition are paused.
internal suspend fun DataClient.awaitVisibleSettings() {
    androidx.compose.runtime.snapshotFlow { foreground && conn == DataClient.Conn.ONLINE }.first { it }
}

@Composable
internal fun UpdateSectionContent() {
    val scope = rememberCoroutineScope()
    var u by remember { mutableStateOf<JSONObject?>(null) }
    var fleet by remember { mutableStateOf<JSONObject?>(null) }
    var optimistic by remember { mutableStateOf(false) }
    var updateError by remember(DataClient.hubAddr) { mutableStateOf("") }
    var fleetError by remember(DataClient.hubAddr) { mutableStateOf("") }
    suspend fun load(m: String, p: JSONObject = JSONObject()) {
        try {
            u = DataClient.call(m, p)
            if (m != "update.status") updateError = ""
        } catch (e: kotlinx.coroutines.CancellationException) { throw e }
        catch (e: Exception) { if (m != "update.status") updateError = e.message ?: Msg.android_failed_generic }
    }
    suspend fun fleetAction(method: String, params: JSONObject = JSONObject()): Result<JSONObject> =
        runCatching { DataClient.call(method, params) }
            .onSuccess { fleetError = "" }
            .onFailure {
                if (it is kotlinx.coroutines.CancellationException) throw it
                fleetError = it.message ?: Msg.android_failed_generic
            }
    suspend fun loadFleet() {
        runCatching { DataClient.call("fleet.update.status") }.onSuccess {
            fleet = it
            if (!it.optBoolean("running")) optimistic = false
        }
    }
    suspend fun startFleet(machineId: String? = null, providerId: String? = null) {
        optimistic = true
        val p = JSONObject()
        if (machineId != null) p.put("machines", org.json.JSONArray().put(machineId))
        if (providerId != null) p.put("providers", org.json.JSONArray().put(providerId))
        fleetAction("fleet.update.start", p).onSuccess {
            val st = it.optJSONObject("state")
            if (st != null) fleet = st
        }
        if (fleet?.optBoolean("running") != true) optimistic = false
    }
    suspend fun setSilent(key: String, value: Boolean) {
        fleetAction("fleet.update.settings", JSONObject().put(key, value)).onSuccess { fleet = it }
    }
    LaunchedEffect(DataClient.conn) {
        load("update.status")
        loadFleet()
    }
    val isRunning = optimistic || (fleet?.optBoolean("running") == true)
    LaunchedEffect(isRunning) {
        while (isRunning) {
            delay(2000)
            DataClient.awaitVisibleSettings()
            loadFleet()
        }
    }
    val s = u
    if (s == null) {
        DMono(Msg.settings_tailscale_notconnected, dcs.onSurfaceVariant, 12)
    } else {
        Text(streamed(Msg.android_hub_update_row(s.optString("current"))), color = dcs.onSurface, fontFamily = BpUi, fontSize = 15.sp, fontWeight = FontWeight.Medium)
        Text(streamed(Tr.t(s.optString("line"))), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp, modifier = Modifier.testTag("settings.update.line"))
        SettingsChoice(
            options = listOf("stable" to Msg.settings_channel_stable, "beta" to Msg.settings_channel_beta, "nightly" to "Nightly"),
            selectedValue = s.optString("channel"),
            tagOf = { "settings.update.$it" },
        ) { c ->
            scope.launch { load("update.channel", JSONObject().put("channel", c)) }
        }
        if (updateError.isNotEmpty()) DMono(Tr.t(updateError), dcs.error, 12)
        if (s.optBoolean("canCheck")) {
            DBtn(Msg.settings_update_check, false, small = true, modifier = Modifier.testTag("settings.update.check")) {
                scope.launch { load("update.check"); delay(3000); load("update.status") }
            }
        }

        HorizontalDivider(color = dcs.outlineVariant)
        Text(Msg.fleet_title, color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        Text(Msg.fleet_desc, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 12.sp)
        val failedCount = fleet?.optJSONObject("summary")?.optInt("failed", 0) ?: 0
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (failedCount > 0 && !isRunning) {
                DBtn("${Msg.fleet_retry_failed} ($failedCount)", true, small = true, modifier = Modifier.testTag("settings.fleet.retryFailed")) {
                    scope.launch {
                        optimistic = true
                        fleetAction("fleet.update.start", JSONObject().put("retryFailed", true)).onSuccess { res ->
                            fleet = res.optJSONObject("state") ?: fleet
                        }
                        optimistic = false
                    }
                }
            }
            DBtn(if (isRunning) Msg.fleet_updating else Msg.fleet_start, failedCount == 0 || isRunning, small = true, modifier = Modifier.testTag("settings.fleet.start")) {
                if (!isRunning) scope.launch { startFleet() }
            }
            if (isRunning) {
                DBtn(Msg.fleet_cancel, false, small = true, modifier = Modifier.testTag("settings.fleet.cancel")) {
                    scope.launch {
                        fleetAction("fleet.update.cancel").onSuccess { fleet = it }
                        optimistic = false
                    }
                }
            }
        }
        if (fleetError.isNotEmpty()) DMono(Tr.t(fleetError), dcs.error, 12)
        val okColor = if (dcs.background.red > 0.5f) Color(0xFF1F7A3F) else Color(0xFF3FB950)
        val warnColor = if (dcs.background.red > 0.5f) Color(0xFF9A6700) else Color(0xFFE3B341)
        val machines = fleet?.optJSONArray("machines")
        if (machines != null && machines.length() > 0) {
            for (i in 0 until machines.length()) {
                val m = machines.optJSONObject(i) ?: continue
                val mid = m.optString("id")
                val online = m.optBoolean("online", true)
                val provs = m.optJSONArray("providers")
                val app = m.optJSONObject("app")
                var mFailed = if (app?.optString("state") == "failed") 1 else 0
                if (provs != null) {
                    for (j in 0 until provs.length()) {
                        if (provs.optJSONObject(j)?.optString("state") == "failed") mFailed++
                    }
                }
                val mState = m.optString("state")
                val (badgeText, badgeColor) = when {
                    !online -> Msg.fleet_offline to warnColor
                    mFailed > 0 -> "$mFailed ${Msg.fleet_state_failed}" to dcs.error
                    mState == "waiting_idle" -> Msg.fleet_state_waiting to warnColor
                    mState == "updated" -> Msg.fleet_state_updated to okColor
                    mState == "done" -> Msg.fleet_state_uptodate to okColor
                    mState == "updating" || mState == "checking" -> Msg.fleet_updating to dcs.primary
                    else -> mState to dcs.onSurfaceVariant
                }
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(streamed(m.optString("name")), color = if (online) dcs.onSurface else dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                        Text(streamed(badgeText), color = badgeColor, fontFamily = BpMono, fontSize = 11.sp, fontWeight = FontWeight.Medium)
                        if (!online && !isRunning) {
                            DBtn(Msg.fleet_retry, false, small = true) { scope.launch { startFleet(mid, null) } }
                        }
                    }
                    if (!online) {
                        Text(streamed(m.optString("note").ifEmpty { Msg.fleet_offline_skipped }), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp)
                    } else {
                        if (app != null && app.optString("state").isNotEmpty()) {
                            val ast = app.optString("state")
                            val acol = when (ast) {
                                "failed" -> dcs.error
                                "updated" -> okColor
                                "waiting_idle" -> warnColor
                                else -> dcs.onSurfaceVariant
                            }
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                                Text(streamed("${Msg.fleet_app} · ${app.optString("note")}"), color = acol, fontFamily = BpUi, fontSize = 11.sp, modifier = Modifier.weight(1f))
                                if (app.optBoolean("retryable") && !isRunning) {
                                    DBtn(Msg.fleet_retry, false, small = true) { scope.launch { startFleet(mid, null) } }
                                }
                            }
                        }
                        if (provs != null) {
                            for (j in 0 until provs.length()) {
                                val p = provs.optJSONObject(j) ?: continue
                                val pst = p.optString("state")
                                val pcol = when (pst) {
                                    "failed" -> dcs.error
                                    "updated" -> okColor
                                    "waiting_idle" -> warnColor
                                    else -> dcs.onSurfaceVariant
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Text(streamed("${p.optString("title")} · ${p.optString("note").ifEmpty { pst }}"), color = pcol, fontFamily = BpUi, fontSize = 11.sp, modifier = Modifier.weight(1f))
                                    if (p.optBoolean("retryable") && !isRunning) {
                                        DBtn(Msg.fleet_retry, false, small = true) { scope.launch { startFleet(mid, p.optString("id")) } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        HorizontalDivider(color = dcs.outlineVariant)
        Text(Msg.fleet_silent_title, color = dcs.onSurface, fontFamily = BpUi, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
        val silent = fleet?.optJSONObject("silent")
        val appOn = silent?.optBoolean("appEnabled", true) ?: true
        val provOn = silent?.optBoolean("providersEnabled", false) ?: false
        val peersOn = silent?.optBoolean("peersEnabled", true) ?: true
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(modifier = Modifier.weight(1f)) {
                Text(Msg.fleet_silent_app, color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                Text(Msg.fleet_silent_app_desc, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp)
            }
            Switch(checked = appOn, onCheckedChange = { scope.launch { setSilent("app", it) } })
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(modifier = Modifier.weight(1f)) {
                Text(Msg.fleet_silent_providers, color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                Text(Msg.fleet_silent_providers_desc, color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp)
            }
            Switch(checked = provOn, onCheckedChange = { scope.launch { setSilent("providers", it) } })
        }
        if (provOn) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(Msg.fleet_silent_peers, color = dcs.onSurface, fontFamily = BpUi, fontSize = 13.sp, modifier = Modifier.weight(1f))
                Switch(checked = peersOn, onCheckedChange = { scope.launch { setSilent("peers", it) } })
            }
        }
        val logLine = silent?.optString("summaryLine").orEmpty()
        if (logLine.isNotEmpty()) {
            Text(streamed(logLine), color = dcs.onSurfaceVariant, fontFamily = BpUi, fontSize = 11.sp, modifier = Modifier.testTag("settings.silent.log"))
        }
    }
}

@Composable
internal fun PermissionsSettingsContent() {
    val scope = rememberCoroutineScope()
    val online = DataClient.conn == DataClient.Conn.ONLINE
    var grants by remember { mutableStateOf<List<JSONObject>?>(null) }
    var confirming by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }

    suspend fun load(revoke: String? = null) {
        busy = true
        failure = null
        try {
            val reply = if (revoke == null) DataClient.call("approval.grants.get")
            else DataClient.call("approval.grants.revoke", JSONObject().put("id", revoke))
            val arr = reply.optJSONArray("grants")
            grants = if (arr == null) emptyList() else (0 until arr.length()).mapNotNull { arr.optJSONObject(it) }
            confirming = null
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            failure = if (revoke == null) Msg.approval_grants_load_failed else Msg.approval_grants_revoke_failed
        } finally {
            busy = false
        }
    }

    LaunchedEffect(Unit) {
        if (online) load() else failure = Msg.approval_grants_load_failed
    }
    failure?.let {
        DText(it, dcs.error, 13, lines = 3)
        if (grants == null) DBtn(Msg.gpui_c_kicad_try_again, false, online && !busy, small = true) { scope.launch { load() } }
    }
    if (grants == null && failure == null) LinearProgressIndicator(Modifier.fillMaxWidth())
    if (grants?.isEmpty() == true) DText(Msg.approval_grants_empty, dcs.onSurfaceVariant, 14)
    grants.orEmpty().forEach { row ->
        val id = row.optString("id")
        val tool = row.optString("tool")
        val scopeStr = row.optString("scope")
        val statusStr = row.optString("status")
        val threadTitle = row.optString("thread_title")
        val projectName = row.optString("project_name")
        val expiresAt = row.optLong("expires_at_ms")
        val untilRevoked = row.optBoolean("until_revoked")
        DLine()
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            DText(tool, dcs.onSurface, 15, bold = true, lines = 3)
            val context = when (scopeStr) {
                "this_project" -> if (projectName.isBlank()) Msg.approval_grants_project_scope else Msg.approval_grants_project_named(projectName)
                "session", APPROVAL_UNTIL_TIME -> if (threadTitle.isBlank()) Msg.approval_grants_thread_scope else Msg.approval_grants_thread_named(threadTitle)
                else -> threadTitle
            }
            if (context.isNotEmpty()) DText(context, dcs.onSurfaceVariant, 13, lines = 3)
            val statusLabel = when (statusStr) {
                "active" -> Msg.approval_grants_active
                "expired" -> Msg.approval_grants_expired
                "revoked" -> Msg.approval_grants_revoked
                else -> null
            }
            statusLabel?.let { DMono(it, dcs.onSurfaceVariant, 11) }
            val duration = when {
                expiresAt > 0 -> Msg.approval_scope_until(HubSays.dateTime(expiresAt))
                untilRevoked -> Msg.approval_grants_until_revoked
                else -> null
            }
            duration?.let { DMono(it, dcs.onSurfaceVariant, 11) }
            if (statusStr == "active") {
                val confirm = confirming == id
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    DBtn(
                        if (confirm) Msg.approval_grants_confirm else Msg.approval_grants_revoke,
                        false,
                        online && !busy,
                        small = true,
                        danger = true,
                    ) {
                        if (confirm) scope.launch { load(id) } else confirming = id
                    }
                    if (confirm) DBtn(Msg.common_cancel, false, !busy, small = true) { confirming = null }
                }
            }
        }
    }
}
