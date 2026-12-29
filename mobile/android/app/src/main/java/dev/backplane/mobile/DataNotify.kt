package dev.backplane.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import org.json.JSONObject
import kotlin.math.roundToInt

data class PushCategoryDef(
    val key: String,
    val title: () -> String,
    val defaultOn: Boolean,
)

data class PushActiveSession(
    val kind: String = "desktop",
    val focused: Boolean = false,
    val thread: String = "",
    val active: Boolean = false,
    val idleS: Int = 0,
)

data class PushDeviceDiag(
    val handle: String = "",
    val name: String = "",
    val platform: String = "ios",
    val env: String = "production",
    val bundle: String = "",
    val mute: Boolean = false,
    val registeredAt: Long = 0L,
    val lastStatus: String = "none",
    val lastError: String = "",
    val lastErrorHint: String = "",
    val lastRawCode: String = "",
    val lastAt: Long = 0L,
)

data class PushStatusSnapshot(
    val transport: String = "unconfigured",
    val transportSource: String = "",
    val timeoutS: Int = 60,
    val allOff: Boolean = false,
    val deferredCount: Int = 0,
    val nextDeferredInS: Int? = null,
    val anyActive: Boolean = false,
    val activeSessions: List<PushActiveSession> = emptyList(),
    val settings: Map<String, String> = emptyMap(),
    val devices: List<PushDeviceDiag> = emptyList(),
)

data class PushTestDeviceOutcome(
    val handle: String = "",
    val name: String = "",
    val platform: String = "ios",
    val env: String = "production",
    val status: String = "error",
    val rawCode: String = "",
    val reasonCode: String = "",
    val reason: String = "",
    val hint: String = "",
)

data class PushTestOutcome(
    val status: String = "error",
    val suppressed: Boolean = false,
    val transport: String = "unconfigured",
    val sent: Int = 0,
    val failed: Int = 0,
    val rawCode: String = "",
    val reasonCode: String = "",
    val reason: String = "",
    val hint: String = "",
    val results: List<PushTestDeviceOutcome> = emptyList(),
)

/** Pure model/helpers for Settings → Notifications (Android). */
object PushNotifyLogic {
    /** The hub's rows this page has no control of its own for: sounds, quiet hours (on or off, the two times) and urgent asks. */
    fun others(rows: List<JSONObject>): List<JSONObject> = rows.filter { r ->
        val b = r.optJSONArray("buttons")
        b != null && (0 until b.length()).mapNotNull { b.optJSONObject(it) }.any { other(it.optString("action"), it.optString("value")) }
    }
    fun other(action: String, value: String) = action == "notify-quiet" || action == "setting" && value.substringBefore('=') in setOf("notify.sound", "notify.quiet.urgent")
    val categories: List<PushCategoryDef> = listOf(
        PushCategoryDef("notify.needs", { Msg.push_ui_cat_needs_title }, true),
        PushCategoryDef("notify.mailroom", { Msg.push_ui_cat_mailroom_title }, true),
        PushCategoryDef("notify.turns", { Msg.push_ui_cat_turns_title }, false),
        PushCategoryDef("notify.swarm", { Msg.push_ui_cat_swarm_title }, true),
        PushCategoryDef("notify.system", { Msg.push_ui_cat_system_title }, true),
        PushCategoryDef("notify.reminders", { Msg.push_ui_cat_reminders_title }, true),
    )

    val timeoutPresets: List<Pair<String, () -> String>> = listOf(
        "30" to { Msg.push_ui_timeout_s30 },
        "60" to { Msg.push_ui_timeout_s60 },
        "120" to { Msg.push_ui_timeout_s120 },
        "300" to { Msg.push_ui_timeout_s300 },
        "0" to { Msg.push_ui_timeout_s0 },
    )

    fun isCategoryOn(settings: Map<String, String>, def: PushCategoryDef): Boolean = when (settings[def.key]) {
        "on" -> true
        "off" -> false
        else -> def.defaultOn
    }

    fun areAllOff(settings: Map<String, String>): Boolean = categories.all { !isCategoryOn(settings, it) }

    fun normalizeTimeout(seconds: Int): String = when {
        seconds <= 0 -> "0"
        seconds <= 30 -> "30"
        seconds <= 60 -> "60"
        seconds <= 120 -> "120"
        else -> "300"
    }

    fun errorMessageForRawCode(rawCode: String): String = when (rawCode) {
        "BadDeviceToken" -> Msg.push_ui_err_baddevicetoken
        "Unregistered" -> Msg.push_ui_err_unregistered
        "DeviceTokenNotForTopic" -> Msg.push_ui_err_devicetokennotfortopic
        "InvalidProviderToken" -> Msg.push_ui_err_invalidprovidertoken
        "ExpiredProviderToken" -> Msg.push_ui_err_expiredprovidertoken
        "TopicDisallowed" -> Msg.push_ui_err_topicdisallowed
        "BadTopic" -> Msg.push_ui_err_badtopic
        "ApnsUnconfigured" -> Msg.push_ui_err_apnsunconfigured
        "TooManyRequests" -> Msg.push_ui_err_toomanyrequests
        "BadCollapseId" -> Msg.push_ui_err_badcollapseid
        "EnterpriseAuthExpired" -> Msg.push_ui_err_enterpriseauthexpired
        "EnterpriseRateLimited" -> Msg.push_ui_err_enterpriseratelimited
        "EnterpriseDeliveryFailed" -> Msg.push_ui_err_enterprisedeliveryfailed
        "NetworkError" -> Msg.push_ui_err_networkerror
        else -> Msg.push_ui_err_unknown
    }

    fun statusLabel(status: String): String = when (status) {
        "ok" -> Msg.push_ui_status_ok
        "error" -> Msg.push_ui_status_error
        "dead" -> Msg.push_ui_status_dead
        "suppressed" -> Msg.push_ui_status_suppressed
        "deferred" -> Msg.push_ui_status_deferred
        "no_devices" -> Msg.push_ui_status_no_devices
        else -> Msg.push_ui_status_none
    }

    fun envLabel(env: String): String = when (env) {
        "sandbox" -> Msg.push_ui_env_sandbox
        "fcm" -> Msg.push_ui_env_fcm
        else -> Msg.push_ui_env_production
    }

    fun transportLabel(transport: String): String = when (transport) {
        "apns" -> Msg.push_ui_transport_apns
        "enterprise" -> Msg.push_ui_transport_enterprise
        "sink" -> Msg.push_ui_transport_sink
        else -> Msg.push_ui_transport_unconfigured
    }

    fun reasonMessage(code: String): String? = when (code) {
        "suppressed_active_session" -> Msg.push_ui_reason_active
        "suppressed_viewing_thread" -> Msg.push_ui_reason_viewing
        "suppressed_category_off" -> Msg.push_ui_reason_catoff
        "deferred_active_session" -> Msg.push_ui_reason_deferred
        else -> null
    }

    fun formatCountdown(secs: Int): String {
        val s = secs.coerceAtLeast(0)
        return if (s < 60) Msg.push_ui_in_secs(s) else Msg.push_ui_in_mins((s + 59) / 60)
    }

    fun displayDeviceName(name: String): String = name.trim().ifEmpty { Msg.push_ui_device_unnamed }

    fun relativeTime(epochSec: Long, nowSec: Long = System.currentTimeMillis() / 1000L): String {
        if (epochSec <= 0L) return Msg.push_ui_time_never
        val diff = (nowSec - epochSec).coerceAtLeast(0L)
        if (diff < 60L) return Msg.push_ui_time_justnow
        val mins = diff / 60L
        if (mins < 60L) return Msg.push_ui_time_mins(mins)
        val hrs = mins / 60L
        if (hrs < 48L) return Msg.push_ui_time_hours(hrs)
        return Msg.push_ui_time_days(hrs / 24L)
    }

    fun parseStatus(j: JSONObject): PushStatusSnapshot {
        val settingsObj = j.optJSONObject("settings")
        val settings = buildMap {
            if (settingsObj != null) {
                val keys = settingsObj.keys()
                while (keys.hasNext()) {
                    val k = keys.next()
                    put(k, settingsObj.optString(k, ""))
                }
            }
        }
        val activeArr = j.optJSONArray("active_sessions")
        val sessions = if (activeArr == null) emptyList() else (0 until activeArr.length()).mapNotNull { i ->
            val o = activeArr.optJSONObject(i) ?: return@mapNotNull null
            PushActiveSession(
                kind = o.optString("kind", "desktop"),
                focused = o.optBoolean("focused", false),
                thread = o.optString("thread", ""),
                active = o.optBoolean("active", false),
                idleS = o.optInt("idle_s", 0),
            )
        }
        val devArr = j.optJSONArray("devices")
        val devices = if (devArr == null) emptyList() else (0 until devArr.length()).mapNotNull { i ->
            val o = devArr.optJSONObject(i) ?: return@mapNotNull null
            PushDeviceDiag(
                handle = o.optString("handle", ""),
                name = o.optString("name", ""),
                platform = o.optString("platform", "ios"),
                env = o.optString("env", "production"),
                bundle = o.optString("bundle", ""),
                mute = o.optBoolean("mute", false),
                registeredAt = o.optLong("registered_at", 0L),
                lastStatus = o.optString("last_status", "none"),
                lastError = o.optString("last_error", ""),
                lastErrorHint = o.optString("last_error_hint", ""),
                lastRawCode = o.optString("last_raw_code", ""),
                lastAt = o.optLong("last_at", 0L),
            )
        }
        val timeoutS = if (j.has("timeout_s")) j.optInt("timeout_s", 60) else settings["notify.desk.timeout.s"]?.toIntOrNull() ?: 60
        val allOff = if (j.has("all_off")) j.optBoolean("all_off", false) else areAllOff(settings)
        val lastDelivery = j.optJSONObject("last_delivery")
        val nextDeferredInS: Int? = when {
            j.has("next_deferred_in_s") && !j.isNull("next_deferred_in_s") -> j.optInt("next_deferred_in_s", 0)
            lastDelivery != null && lastDelivery.has("fires_in_s") && !lastDelivery.isNull("fires_in_s") -> lastDelivery.optInt("fires_in_s", 0)
            else -> null
        }
        return PushStatusSnapshot(
            transport = j.optString("transport", "unconfigured"),
            transportSource = j.optString("transport_source", ""),
            timeoutS = timeoutS.coerceAtLeast(0),
            allOff = allOff,
            deferredCount = j.optInt("deferred_count", 0),
            nextDeferredInS = nextDeferredInS,
            anyActive = j.optBoolean("any_active", false),
            activeSessions = sessions,
            settings = settings,
            devices = devices,
        )
    }

    fun parseTest(j: JSONObject): PushTestOutcome {
        val arr = j.optJSONArray("results")
        val res = if (arr == null) emptyList() else (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            PushTestDeviceOutcome(
                handle = o.optString("handle", ""),
                name = o.optString("name", ""),
                platform = o.optString("platform", "ios"),
                env = o.optString("env", "production"),
                status = o.optString("status", "error"),
                rawCode = o.optString("raw_code", ""),
                reasonCode = o.optString("reason_code", ""),
                reason = o.optString("reason", ""),
                hint = o.optString("hint", ""),
            )
        }
        return PushTestOutcome(
            status = j.optString("status", "error"),
            suppressed = j.optBoolean("suppressed", false),
            transport = j.optString("transport", "unconfigured"),
            sent = j.optInt("sent", 0),
            failed = j.optInt("failed", 0),
            rawCode = j.optString("raw_code", ""),
            reasonCode = j.optString("reason_code", ""),
            reason = j.optString("reason", ""),
            hint = j.optString("hint", ""),
            results = res,
        )
    }
}

/** Settings → Notifications: hub-synced 3-section Notifications & Push Diagnostics (with notify.page fallback). */
object DataNotify {
    var rows by mutableStateOf<List<JSONObject>>(emptyList()); private set
    var status by mutableStateOf<PushStatusSnapshot?>(null); private set
    var error by mutableStateOf(""); private set
    var testBusy by mutableStateOf(false); private set
    var testOutcome by mutableStateOf<PushTestOutcome?>(null); private set
    var testError by mutableStateOf(""); private set
    val available get() = DataClient.has("notifysettings") || DataClient.has("push")

    suspend fun load() {
        try {
            status = PushNotifyLogic.parseStatus(DataClient.call("push.status"))
            error = ""
        } catch (_: Exception) {
            // Older hub without push.status: fall back to notify.page rows below
        }
        try {
            rows = DataClient.call("notify.page").optJSONArray("rows").let { a ->
                if (a == null) emptyList() else (0 until a.length()).mapNotNull { a.optJSONObject(it) }
            }
            if (status == null) error = ""
        } catch (e: Exception) {
            if (status == null) error = e.message ?: ""
        }
    }

    /** False when the hub refused it. */
    suspend fun act(action: String, value: String, fields: Map<String, String> = emptyMap()): Boolean {
        if (action == "notify-sound-test") {
            DataClient.playTestSound()
            return true
        }
        val refused = try {
            DataClient.call("notify.page.act", JSONObject().put("action", action).put("value", value).put("fields", JSONObject(fields as Map<*, *>)))
            if (action == "setting" && value.startsWith("notify.sound=")) {
                DataClient.notifySoundEnabled = value != "notify.sound=off"
            }
            if (action == "setting" && value.startsWith("notify.sound.volume=")) {
                value.removePrefix("notify.sound.volume=").toIntOrNull()?.let {
                    DataClient.notifySoundVolume = it.coerceIn(0, 100)
                }
            }
            ""
        } catch (e: Exception) { e.message ?: "" }
        load()
        if (refused.isNotEmpty()) error = refused
        return refused.isEmpty()
    }

    suspend fun sendTest(force: Boolean = true) {
        if (testBusy) return
        testBusy = true
        testError = ""
        try {
            testOutcome = PushNotifyLogic.parseTest(DataClient.call("push.test", JSONObject().put("force", force)))
        } catch (e: Exception) {
            testOutcome = null
            testError = e.message ?: Msg.push_ui_err_unknown
        } finally {
            testBusy = false
            load()
        }
    }
}

/** The two times of the quiet hours: once the hub has them its own are shown, so a later Save never sends old ones. */
private const val QUIET_BOXES = "qfrom qto"

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun NotifySettings(highlighted: Boolean = false) {
    val scope = rememberCoroutineScope()
    LaunchedEffect(DataClient.conn) { if (DataClient.conn == DataClient.Conn.ONLINE) DataNotify.load() }
    val snap = DataNotify.status
    if (snap == null) {
        PageRows("", "notify", DataNotify.rows, DataNotify.error, highlighted = highlighted) { action, value, sent -> if (DataNotify.act(action, value, sent) && action == "notify-quiet") QUIET_BOXES else null }
        return
    }

    val shape = RoundedCornerShape(10.dp)
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(Msg.android_notify_head, color = dcs.onSurface, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        // 1. What to notify me about
        SettingsSection(Msg.push_ui_sec_categories, upper = true)
        if (snap.allOff || PushNotifyLogic.areAllOff(snap.settings)) {
            Column(
                Modifier
                    .fillMaxWidth()
                    .border(1.dp, dwarn, shape)
                    .background(dcs.surfaceVariant, shape)
                    .padding(10.dp)
                    .testTag("notify.all.off"),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(Msg.push_ui_all_off_title, color = dcs.onSurface, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            }
        }
        PushNotifyLogic.categories.forEach { cat ->
            val checked = PushNotifyLogic.isCategoryOn(snap.settings, cat)
            Row(
                Modifier.fillMaxWidth().testTag("notify.cat.${cat.key}"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(streamed(cat.title()), Modifier.weight(1f), color = dcs.onSurface, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                Switch(checked = checked, onCheckedChange = { on ->
                    scope.launch { DataNotify.act("setting", "${cat.key}=${if (on) "on" else "off"}") }
                })
            }
        }

        DLine()

        // 2. While I'm active on desktop or web
        SettingsSection(Msg.push_ui_timeout_label, upper = true)
        val curTimeout = PushNotifyLogic.normalizeTimeout(snap.timeoutS)
        FlowRow(
            Modifier.testTag("notify.timeout"),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            PushNotifyLogic.timeoutPresets.forEach { (value, labelFn) ->
                DBtn(labelFn(), primary = curTimeout == value, small = true, modifier = Modifier.testTag("notify.timeout.$value")) {
                    scope.launch { DataNotify.act("setting", "notify.desk.timeout.s=$value") }
                }
            }
        }
        Text(
            streamed(if (curTimeout == "0") Msg.push_ui_timeout_off_note else Msg.push_ui_timeout_note),
            color = dcs.onSurfaceVariant,
            fontSize = 12.sp,
        )
        val activeKind = snap.activeSessions.firstOrNull { it.active }?.kind ?: snap.activeSessions.firstOrNull()?.kind ?: "desktop"
        val kindWord = if (activeKind == "web") Msg.push_ui_kind_web else Msg.push_ui_kind_desktop
        val timeoutLbl = PushNotifyLogic.timeoutPresets.firstOrNull { it.first == curTimeout }?.second?.invoke() ?: "${curTimeout}s"
        val holding = listOfNotNull(
            if (snap.anyActive && curTimeout != "0") Msg.push_ui_active_now(kindWord, timeoutLbl) else null,
            if (snap.deferredCount > 0) {
                val inS = snap.nextDeferredInS
                if (inS != null && inS > 0) Msg.push_ui_active_deferred_in(snap.deferredCount, PushNotifyLogic.formatCountdown(inS))
                else Msg.push_ui_active_deferred(snap.deferredCount)
            } else null,
        ).joinToString(" · ")
        if (holding.isNotEmpty()) Box(
            Modifier
                .fillMaxWidth()
                .background(dcs.surfaceVariant, shape)
                .padding(8.dp),
        ) {
            DMono(holding, dcs.onSurfaceVariant, size = 11, lines = 4)
        }

        // the hub's rows this page has no control of its own for: sounds, quiet hours and urgent asks
        PageRows("", "notify", PushNotifyLogic.others(DataNotify.rows), DataNotify.error, highlighted = highlighted) { action, value, sent ->
            if (DataNotify.act(action, value, sent) && action == "notify-quiet") QUIET_BOXES else null
        }

        // Notification volume slider (synced via `notify.sound.volume`)
        val hubVol = snap.settings["notify.sound.volume"]?.toIntOrNull()?.coerceIn(0, 100) ?: DataClient.notifySoundVolume
        var sliderVol by remember(hubVol) { mutableStateOf(hubVol.toFloat()) }
        Column(Modifier.fillMaxWidth().testTag("notify.sound.volume")) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                Text(Msg.settings_notify_volume, color = dcs.onSurface, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                DMono("${sliderVol.roundToInt()}%", dcs.onSurfaceVariant, size = 12)
            }
            Slider(
                value = sliderVol,
                onValueChange = { raw ->
                    val snapped = ((raw / 5f).roundToInt() * 5).coerceIn(0, 100)
                    sliderVol = snapped.toFloat()
                    DataClient.notifySoundVolume = snapped
                },
                onValueChangeFinished = {
                    val v = sliderVol.roundToInt().coerceIn(0, 100)
                    scope.launch { DataNotify.act("setting", "notify.sound.volume=$v") }
                },
                valueRange = 0f..100f,
                steps = 19,
            )
        }

        DLine()

        // 3. Devices & delivery
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            SettingsSection(Msg.push_ui_sec_devices, upper = true)
            DMono(
                PushNotifyLogic.transportLabel(snap.transport),
                if (snap.transport == "unconfigured") dwarn else dok,
                size = 11,
                modifier = Modifier.testTag("notify.transport"),
            )
        }

        if (snap.transport == "unconfigured") {
            Box(
                Modifier
                    .fillMaxWidth()
                    .border(1.dp, dwarn, shape)
                    .background(dcs.surfaceVariant, shape)
                    .padding(10.dp)
                    .testTag("notify.transport.unconfigured"),
            ) {
                Text(Msg.push_ui_err_apnsunconfigured, color = dcs.onSurfaceVariant, fontSize = 12.sp)
            }
        }

        if (snap.devices.isEmpty()) {
            Column(
                Modifier
                    .fillMaxWidth()
                    .border(1.dp, dcs.outlineVariant, shape)
                    .background(dcs.surfaceVariant, shape)
                    .padding(10.dp)
                    .testTag("notify.devices.empty"),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(Msg.push_ui_devices_empty_mobile_title, color = dcs.onSurface, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                Text(Msg.push_ui_devices_empty_mobile_note, color = dcs.onSurfaceVariant, fontSize = 12.sp)
            }
        } else {
            snap.devices.forEach { dev ->
                val hasErr = dev.lastStatus == "error" || dev.lastStatus == "dead" || dev.lastRawCode.isNotEmpty()
                val regStr = Msg.push_ui_device_registered(PushNotifyLogic.relativeTime(dev.registeredAt))
                val lastStr = if (dev.lastAt > 0L) {
                    Msg.push_ui_device_last_push(PushNotifyLogic.statusLabel(dev.lastStatus), PushNotifyLogic.relativeTime(dev.lastAt))
                } else {
                    Msg.push_ui_device_last_none
                }
                Column(
                    Modifier
                        .fillMaxWidth()
                        .border(1.dp, if (hasErr) dcs.error else dcs.outlineVariant, shape)
                        .background(dcs.surfaceVariant, shape)
                        .padding(10.dp)
                        .testTag("notify.device.${dev.handle}"),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(streamed(PushNotifyLogic.displayDeviceName(dev.name)), color = dcs.onSurface, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                DMono(if (dev.platform == "android") Msg.push_ui_platform_android else Msg.push_ui_platform_ios, dcs.onSurfaceVariant, size = 10)
                                DMono(PushNotifyLogic.envLabel(dev.env), if (dev.env == "sandbox") dwarn else dcs.onSurfaceVariant, size = 10)
                            }
                        }
                        DBtn(if (dev.mute) Msg.push_ui_device_unmute_btn else Msg.push_ui_device_mute_btn, primary = false, small = true) {
                            scope.launch { DataNotify.act("notify-mute", "${dev.handle}=${if (dev.mute) "off" else "on"}") }
                        }
                    }
                    DMono(
                        "$regStr · $lastStr${if (dev.mute) " · ${Msg.push_ui_device_muted}" else ""}",
                        dcs.onSurfaceVariant,
                        size = 11,
                        lines = 3,
                    )
                    if (hasErr) {
                        Column(
                            Modifier
                                .fillMaxWidth()
                                .background(dcs.surface, shape)
                                .padding(8.dp),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Text(streamed(PushNotifyLogic.errorMessageForRawCode(dev.lastRawCode)), color = dcs.onSurface, fontSize = 12.sp)
                            if (dev.lastRawCode.isNotEmpty()) {
                                DMono(Msg.push_ui_err_code(dev.lastRawCode), dcs.onSurfaceVariant, size = 10, lines = 2)
                            }
                        }
                    }
                }
            }
        }

        // Send test notification
        DBtn(
            label = if (DataNotify.testBusy) Msg.push_ui_test_sending else Msg.push_ui_test_btn,
            primary = true,
            enabled = !DataNotify.testBusy && snap.devices.isNotEmpty(),
            modifier = Modifier.testTag("notify.test.btn"),
        ) {
            scope.launch { DataNotify.sendTest(force = false) }
        }
        if (snap.devices.isEmpty()) {
            Text(Msg.push_ui_test_disabled_nodevices, color = dcs.onSurfaceVariant, fontSize = 12.sp)
        }
        if (DataNotify.testError.isNotEmpty()) {
            Text(streamed(DataNotify.testError), color = dcs.error, fontSize = 12.sp)
        } else {
            val res = DataNotify.testOutcome
            if (res != null) {
                Column(
                    Modifier
                        .fillMaxWidth()
                        .border(1.dp, if (res.suppressed) dwarn else if (res.failed > 0) dcs.error else dok, shape)
                        .background(dcs.surfaceVariant, shape)
                        .padding(10.dp)
                        .testTag("notify.test.result"),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (res.suppressed) {
                        Text(streamed(PushNotifyLogic.reasonMessage(res.reasonCode) ?: Msg.push_ui_test_suppressed), color = dcs.onSurface, fontSize = 12.sp)
                        DBtn(Msg.push_ui_test_anyway, primary = true, small = true) {
                            scope.launch { DataNotify.sendTest(force = true) }
                        }
                    } else {
                        val summary = when {
                            res.sent > 0 && res.failed > 0 -> Msg.push_ui_test_mixed(res.sent, res.failed)
                            res.failed > 0 -> Msg.push_ui_test_failed(res.failed)
                            else -> Msg.push_ui_test_sent(res.sent)
                        }
                        Text(
                            streamed(summary),
                            color = if (res.failed > 0) dcs.error else dok,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.Medium,
                        )
                        res.results.forEach { r ->
                            val base = "${PushNotifyLogic.displayDeviceName(r.name)}: ${PushNotifyLogic.statusLabel(r.status)}"
                            val line = if (r.rawCode.isEmpty()) base else "$base — ${PushNotifyLogic.errorMessageForRawCode(r.rawCode)} (${Msg.push_ui_err_code(r.rawCode)})"
                            DMono(line, dcs.onSurfaceVariant, size = 11, lines = 4)
                        }
                    }
                }
            }
        }
    }
}
