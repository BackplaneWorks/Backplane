package dev.backplane.mobile

import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import org.json.JSONObject

/** Extracts a safe http(s) URL returned by `machines.page.act` (e.g. `enterprise-login`) for one-click browser open. */
internal fun machinesActOpenUrl(reply: JSONObject?): String? {
    val u = reply?.optString("url", "")?.trim().orEmpty()
    return u.takeIf { it.isNotEmpty() && PageRow.webUrl(it) }
}

/** Trims pasted sign-in codes/keys (`sikeys`/`sicode`) before `machines.page.act` sends `secret-save`. */
internal fun machinesActFields(action: String, fields: Map<String, String>): Map<String, String> =
    if (action != "secret-save") fields
    else fields.mapValues { (k, v) -> if (k == "sikeys" || k == "sicode") v.trim() else v }

/** Pending label for an async Settings/Machines action while its hub round-trip is in flight, or null for instant actions. */
internal fun machinesPendingLabel(action: String, value: String): String? = when (action) {
    "machine-home", "machine-home-replace", "alwayson-move", "alwayson-move-replace" -> "Moving…"
    "machine-home-reclaim" -> "Reclaiming…"
    "machine-home-preflight" -> "Checking…"
    "fleet-update-start" -> "Updating…"
    "fleet-update-retry", "fleet-update-retry-failed" -> "Retrying…"
    "fleet-update-cancel" -> "Cancelling…"
    "secret-save" -> if (value.startsWith("@signin")) "Sending…" else null
    "machine-signin", "machine-signin-sync" -> "Starting…"
    "machine-signin-install" -> "Installing…"
    "machine-signin-open" -> "Checking…"
    "enterprise-connect", "enterprise-vm-connect", "enterprise-autolink-reconnect" -> "Connecting…"
    else -> null
}

/** Optimistic in-flight tracker for async Settings/Machines buttons (0 ms feedback on tap, double-submit guard). */
internal class PageActionPending(private val entries: MutableMap<Pair<String, String>, String> = mutableMapOf()) {
    fun labelFor(action: String, value: String): String? = entries[action to value]
    fun isPending(action: String, value: String): Boolean = entries.containsKey(action to value)
    /** Marks `(action, value)` in flight if it has a pending label. Returns `false` if already pending (double-submit guard). */
    fun start(action: String, value: String): Boolean {
        val label = machinesPendingLabel(action, value) ?: return true
        val key = action to value
        if (entries.containsKey(key)) return false
        entries[key] = label
        return true
    }
    fun finish(action: String, value: String) {
        entries.remove(action to value)
    }
}

/** The masked sign-in field to clear after `machines.page.act`: only cleared when the hub accepted the send. */
internal fun machinesClearField(action: String, value: String, ok: Boolean): String? =
    if (ok && action == "secret-save") (if (value == "@signin-sync") "sicode" else "sikeys") else null

/** Settings, Machines: the hub's rows (machines.page), drawn by the same PageRows as Voice. A press goes to machines.page.act {action, value, fields}. */
object DataMachines {
    var rows by mutableStateOf<List<JSONObject>>(emptyList()); private set
    var error by mutableStateOf(""); private set
    /** The hub says the page changes by itself now (a sign-in on another machine runs): read again every 2 s while it does. */
    var busy by mutableStateOf(false); private set
    var openingTerminal by mutableStateOf(false); private set
    val available get() = DataClient.has("machines")

    suspend fun load() {
        try { val r = DataClient.call("machines.page"); rows = r.optJSONArray("rows").let { a -> if (a == null) emptyList() else (0 until a.length()).mapNotNull { a.optJSONObject(it) } }; busy = r.optBoolean("busy"); error = "" }
        catch (e: Exception) { error = e.message ?: "" }
    }
    suspend fun act(action: String, value: String, fields: Map<String, String>, openTerm: ((String) -> Unit)? = null, openUrl: ((String) -> Unit)? = null): Boolean {
        val sendFields = machinesActFields(action, fields)
        var actError = ""
        val ok = try {
            if (action == "machine-terminal-open") {
                if (openingTerminal) return false
                val name = rows.asSequence().flatMap { row ->
                    val buttons = row.optJSONArray("buttons")
                    (0 until (buttons?.length() ?: 0)).asSequence().mapNotNull { buttons?.optJSONObject(it) }
                }.firstOrNull { it.optString("action") == action && it.optString("value") == value && it.optString("machineName").isNotEmpty() }
                    ?.optString("machineName") ?: value
                openingTerminal = true
                try { requireNotNull(openTerm)(Terms.openMachine(value, name)) }
                finally { openingTerminal = false }
                error = ""
                return true
            }
            if (action == "machine-signin-term") {
                if (openingTerminal) return false
                val parts = value.split("\u001f", limit = 2)
                if (parts.size != 2) return false
                openingTerminal = true
                try { requireNotNull(openTerm)(Terms.openMachineSignin(parts[0], parts[1], "${parts[1]} · ${parts[0]}")) }
                finally { openingTerminal = false }
                error = ""
                return true
            }
            val reply = DataClient.call("machines.page.act", JSONObject().put("action", action).put("value", value).put("fields", JSONObject(sendFields as Map<*, *>)))
            machinesActOpenUrl(reply)?.let { openUrl?.invoke(it) }
            error = ""
            true
        } catch (e: Exception) {
            actError = e.message ?: ""
            error = actError
            false
        }
        load()
        if (actError.isNotEmpty()) error = actError
        return ok
    }
}

@Composable
internal fun MachinesSettings(highlighted: Boolean = false) {
    val ctx = LocalContext.current
    val open = LocalTermOpen.current
    // also when the bot's presence changes (its home moved): the page says where it runs, and said the old machine until a reconnect
    LaunchedEffect(DataClient.conn, DataClient.presence?.revision) { if (DataClient.conn == DataClient.Conn.ONLINE) DataMachines.load() }
    // while a sign-in there runs, its link, code and screen change without a press: the page is read again every 2 s, as the desktop redraws
    LaunchedEffect(DataClient.conn, DataMachines.busy) {
        while (DataClient.conn == DataClient.Conn.ONLINE && DataMachines.busy) { kotlinx.coroutines.delay(2000); DataClient.awaitVisibleSettings(); DataMachines.load() }
    }
    val filtered = remember(DataMachines.rows) {
        DataMachines.rows.filter { r ->
            val low = r.optString("label").lowercase()
            val bs = r.optJSONArray("buttons")
            val isEntBtn = bs != null && (0 until bs.length()).any { bs.optJSONObject(it)?.optString("action") == "enterprise-login" }
            r.optString("vmId").isNotEmpty() || (!low.contains("enterprise") && !isEntBtn)
        }
    }
    // a masked box's Send (the sign-in panel's): its text is emptied only once the hub accepted it
    if (DataMachines.openingTerminal) DMono(Tr.t("Connecting"), dcs.primary, 13)
    PageRows(Msg.android_machines_head, "machines", filtered, DataMachines.error, highlighted = highlighted) { action, value, sent ->
        val ok = DataMachines.act(action, value, sent, open) { url -> pageLocal(ctx, "open-url", url) }
        machinesClearField(action, value, ok)
    }
}
