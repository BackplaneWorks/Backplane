package dev.backplane.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject

private val machinePhases = mapOf(
    "available" to "Available", "connecting" to "Connecting", "failed" to "Failed", "paired" to "Connected",
    "absent" to "Not installed", "installing" to "Installing", "installed" to "Installed", "signing-in" to "Signing in",
    "device-code" to "Waiting for browser", "oauth" to "Waiting for browser", "verifying" to "Verifying", "signed-in" to "Signed in",
)

@Composable
internal fun MachineSetupDetails(row: JSONObject, pendingLabel: (String, String) -> String? = { _, _ -> null }, press: (JSONObject) -> Unit) {
    val phase = row.optString("phase")
    if (row.has("vmId") || row.has("provider")) machinePhases[phase]?.let { badge ->
        val color = when (phase) { "failed" -> dcs.error; "paired", "signed-in" -> dok; else -> dcs.primary }
        Text(streamed(Tr.t(badge)), Modifier.background(color.copy(alpha = .12f), CircleShape).padding(horizontal = 8.dp, vertical = 3.dp),
            color = color, fontFamily = BpMono, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
    }
    row.optString("deviceCode").takeIf { it.isNotEmpty() }?.let { code ->
        Row(Modifier.fillMaxWidth().background(dcs.surfaceVariant, dShape).padding(10.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(streamed(code), Modifier.weight(1f), color = dcs.onSurface, fontFamily = BpMono, fontSize = 22.sp, fontWeight = FontWeight.Bold)
            CopyChip(Tr.t("Copy"), code)
        }
    }
    val ready = row.optJSONObject("readiness") ?: return
    ready.optJSONArray("checks")?.let { checks ->
        for (index in 0 until checks.length()) {
            val check = checks.getJSONObject(index)
            val done = check.opt("done") as? Boolean
            val status = Tr.key(when (done) {
                true -> "machines.setup.ui.ready"
                false -> "machines.setup.ui.attention"
                null -> "machines.setup.ui.unknown"
            })
            Row(Modifier.semantics(mergeDescendants = true) { stateDescription = status }, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(streamed(when (done) { true -> "✓"; false -> "×"; null -> "?" }), color = when (done) { true -> dok; false -> dwarn; null -> dfaint })
                Text(streamed(Tr.t(check.optString("label"))), color = dcs.onSurface, fontSize = 13.sp)
            }
            check.optJSONArray("buttons")?.let { buttons ->
                for (n in 0 until buttons.length()) {
                    val b = buttons.getJSONObject(n)
                    val pending = pendingLabel(b.optString("action"), b.optString("value"))
                    DBtn(Tr.t(pending ?: b.optString("label")), false, enabled = pending == null, small = true, busy = pending != null) { press(b) }
                }
            }
        }
    }
    for (key in listOf("moves", "stays")) {
        val items = ready.optJSONArray(key) ?: continue
        if (items.length() > 0) {
            Text(streamed(Tr.key("machines.setup.ui." + key)), color = dcs.onSurface, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            Text(streamed((0 until items.length()).joinToString(" · ") { Tr.t(items.getString(it)) }), color = dcs.onSurfaceVariant, fontSize = 13.sp)
        }
    }
}
