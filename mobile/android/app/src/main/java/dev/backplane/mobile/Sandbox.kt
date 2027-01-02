package dev.backplane.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.GppBad
import androidx.compose.material.icons.filled.GppGood
import androidx.compose.material.icons.filled.GppMaybe
import androidx.compose.material.icons.filled.RemoveModerator
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.TextButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.launch
import org.json.JSONObject

// The OS sandbox agent CLIs run in (feature `sandbox`): Settings → Agents → Sandbox draws the hub's rows (`sandbox.page`), and a
// thread's shield opens what its sandbox allows (`sandbox.thread`). The hub decides every word and state; this file only draws.

private fun JSONObject.list(key: String): List<JSONObject> =
    optJSONArray(key)?.let { a -> (0 until a.length()).mapNotNull(a::optJSONObject) }.orEmpty()
private fun JSONObject.strings(key: String): List<String> =
    optJSONArray(key)?.let { a -> (0 until a.length()).map { a.optString(it) } }.orEmpty()

/** One shape per state, the same as the desktop's shield-check / shield-alert / shield-x / shield-off. */
internal fun sandboxGlyph(icon: String): ImageVector = when (icon) {
    "shield-check" -> Icons.Default.GppGood
    "shield-alert" -> Icons.Default.GppMaybe
    "shield-x" -> Icons.Default.GppBad
    "shield-off" -> Icons.Default.RemoveModerator
    else -> Icons.Default.Shield
}

@Composable
internal fun sandboxTone(tone: String): Color = when (tone) {
    "ok" -> dok
    "warn" -> dwarn
    "bad" -> dcs.error
    else -> dcs.onSurfaceVariant
}

private suspend fun sandboxAct(action: String, value: String, project: String = "", field: Pair<String, String>? = null): JSONObject {
    val p = JSONObject().put("action", action).put("value", value).put("project", project)
    if (field != null) p.put("fields", JSONObject().put(field.first, field.second))
    return DataClient.call("sandbox.page.act", p)
}

/** Settings → Agents → Sandbox: the profile, network, folders, projects and what this machine can enforce. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SandboxSettingsContent() {
    val scope = rememberCoroutineScope()
    var page by remember { mutableStateOf<JSONObject?>(null) }
    var busy by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf("") }
    val typed = remember { mutableStateMapOf<String, String>() }

    suspend fun run(call: suspend () -> JSONObject, done: () -> Unit = {}) {
        if (busy) return
        busy = true
        failure = ""
        try {
            page = call()
            done()
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (e: Exception) {
            failure = e.message.orEmpty().ifEmpty { Tr.t("The hub did not answer.") }
        } finally {
            busy = false
        }
    }
    LaunchedEffect(Unit) { run({ DataClient.call("sandbox.page") }) }

    val draw: @Composable (List<JSONObject>) -> Unit = { rows ->
        rows.forEachIndexed { index, row ->
            val label = row.optString("label")
            val note = row.optString("note")
            val buttons = row.list("buttons")
            val fields = row.list("fields")
            val tone = row.optString("tone")
            val isPath = row.optBoolean("path")
            val isProject = row.optString("project").isNotEmpty()
            val heading = !row.optBoolean("intro") && buttons.isEmpty() && fields.isEmpty() && note.isEmpty() && !row.has("mark")
            if (heading) {
                if (index > 0) DLine()
                DMono(Tr.t(label).uppercase(), dfaint, 11, bold = true)
                return@forEachIndexed
            }
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (row.optString("icon").isNotEmpty()) Icon(sandboxGlyph(row.optString("icon")), null, Modifier.size(18.dp), tint = sandboxTone(tone))
                    if (row.optString("mark").isNotEmpty()) DMono(row.optString("mark"), sandboxTone(tone), 13)
                    if (isPath) DMono(label, dcs.onSurface, 13, Modifier.weight(1f, fill = false))
                    else DText(if (isProject) label else Tr.t(label), dcs.onSurface, 15, Modifier.weight(1f, fill = false), bold = true, lines = 2)
                    if (row.optString("value").isNotEmpty()) DMono(row.optString("value"), sandboxTone(tone), 11)
                    if (row.optBoolean("changed")) DMono(Tr.t("Own profile"), dcs.primary, 11)
                }
                if (note.isNotEmpty()) DText(Tr.t(note), if (tone == "bad") dcs.error else dcs.onSurfaceVariant, 12, lines = 8)
                fields.forEach { f ->
                    val name = f.optString("name")
                    DField(typed[name] ?: f.optString("value"), { typed[name] = it }, f.optString("hint"), Modifier.fillMaxWidth().testTag("sandbox.field.$name"), single = true, mono = true)
                }
                if (buttons.isNotEmpty()) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        buttons.forEach { b ->
                            val on = b.optBoolean("on")
                            DBtn(Tr.t(b.optString("label")), on, !busy, small = true) {
                                val field = fields.firstOrNull()?.optString("name")?.let { n -> n to typed[n].orEmpty().trim() }
                                scope.launch {
                                    run({ sandboxAct(b.optString("action"), b.optString("value"), row.optString("project"), field) }) { field?.let { typed.remove(it.first) } }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Column(Modifier.fillMaxWidth().testTag("settings.sandbox"), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (page == null && failure.isEmpty()) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (failure.isNotEmpty()) DText(failure, dcs.error, 13, Modifier.testTag("sandbox.error"), lines = 4)
        val folds = sandboxFolds(page?.list("rows").orEmpty())
        draw(folds.shown)
        SandboxFold("Sandbox by project", folds.projects, "sandbox.fold.projects", draw)
        SandboxFold("What the sandbox allows", folds.details, "sandbox.fold.details", draw)
    }
}

/** One shut line over rows seldom needed; nothing when there are none. */
@Composable
private fun SandboxFold(title: String, rows: List<JSONObject>, tag: String, draw: @Composable (List<JSONObject>) -> Unit) {
    if (rows.isEmpty()) return
    var open by remember { mutableStateOf(false) }
    val count = rows.count { it.optString("project").isNotEmpty() || it.optString("note").isNotEmpty() }
    SettingsAdvancedCard(Tr.t(title), count, tag, open, onToggle = { open = !open }) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 11.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) { draw(rows) }
    }
}

internal class SandboxFolds(val shown: List<JSONObject>, val projects: List<JSONObject>, val details: List<JSONObject>)

/** The hub's rows as the page has them, the split the web page makes (web/src/sandbox-folds.ts): what is in force and chosen, with each project that has a
 *  profile of its own; folded, the projects that follow the hub's, and what each profile allows with what this machine can enforce. */
internal fun sandboxFolds(rows: List<JSONObject>): SandboxFolds {
    val shown = mutableListOf<JSONObject>(); val projects = mutableListOf<JSONObject>(); val details = mutableListOf<JSONObject>()
    var machine = false
    for (r in rows) {
        val label = r.optString("label"); val project = r.optString("project").isNotEmpty(); val path = r.optBoolean("path")
        if (!project && label == "What this machine can enforce") machine = true
        when {
            project -> if (r.optBoolean("changed")) shown += r else projects += r
            machine || (!path && label in setOf("Workspace allows", "Strict allows")) -> details += r
            label != "Projects" || path -> shown += r
        }
    }
    return SandboxFolds(shown, projects, details)
}

/** The thread bar's shield: its shape and tint are the sandbox's state; a press opens the sheet. Nothing shows until the hub has answered, nor while
 *  the state has nothing to say (no tone: the sandbox is off), so the title has the room; the thread's menu opens the sheet in every state ([opened]). */
@Composable
internal fun SandboxBadge(thread: String, status: String, opened: MutableState<Boolean>) {
    if (!DataClient.has("sandbox")) return
    var view by remember(thread) { mutableStateOf<JSONObject?>(null) }
    var open by opened
    suspend fun load() {
        try {
            view = DataClient.call("sandbox.thread", JSONObject().put("thread", thread))
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // no answer: no shield, so nothing is claimed
        }
    }
    // the thread's state changes when its agent starts or stops, which is when its sandbox does
    LaunchedEffect(thread, status, DataClient.conn, open) { load() }
    val v = view ?: return
    val label = v.optString("label")
    if (v.optString("tone") in setOf("ok", "warn", "bad")) IconButton(onClick = { open = true }, modifier = Modifier.testTag("thread.sandbox").semantics { contentDescription = "${Tr.t("Sandbox")}: $label" }) {
        Icon(sandboxGlyph(v.optString("icon")), null, tint = sandboxTone(v.optString("tone")))
    }
    if (open) SandboxSheet(v, { open = false }) { load() }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SandboxSheet(v: JSONObject, close: () -> Unit, reload: suspend () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf("") }
    val tone = sandboxTone(v.optString("tone"))
    fun press(b: JSONObject) {
        if (busy) return
        busy = true
        failure = ""
        scope.launch {
            try {
                sandboxAct(b.optString("action"), b.optString("value"), v.optString("project"))
                reload()
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (e: Exception) {
                failure = e.message.orEmpty()
            } finally {
                busy = false
            }
        }
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.fillMaxWidth(.95f).heightIn(max = 640.dp).background(dcs.surface).padding(14.dp).verticalScroll(rememberScrollState()).testTag("sandbox.sheet"),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(sandboxGlyph(v.optString("icon")), null, Modifier.size(22.dp), tint = tone)
                DText(Tr.t(v.optString("label")), dcs.onSurface, 16, Modifier.weight(1f), bold = true, lines = 2)
                TextButton(onClick = close) { Text(Tr.t("Close")) }
            }
            if (v.optString("machine").isNotEmpty()) DMono(v.optString("machine"), dcs.onSurfaceVariant, 11)
            DText(Tr.t(v.optString("headline")), dcs.onSurface, 14)
            v.strings("gaps").forEach { DText(it, dwarn, 13) }
            if (failure.isNotEmpty()) DText(failure, dcs.error, 13)
            DLine()
            v.list("lines").forEach { l ->
                DMono(Tr.t(l.optString("label")).uppercase(), dfaint, 10, bold = true)
                DText(Tr.t(l.optString("text")), dcs.onSurface, 13)
            }
            val writable = v.strings("writable")
            if (writable.isNotEmpty()) {
                DMono(Tr.t("Writable now").uppercase(), dfaint, 10, bold = true)
                writable.take(6).forEach { DMono(it, dcs.onSurface, 12) }
                if (writable.size > 6) DMono("+${writable.size - 6}", dcs.onSurfaceVariant, 11)
            }
            if (v.optString("source_text").isNotEmpty()) {
                DMono(Tr.t("Set by").uppercase(), dfaint, 10, bold = true)
                DText(v.optString("source_text"), dcs.onSurface, 13)
            }
            val denials = v.list("denials")
            if (denials.isNotEmpty()) {
                DLine()
                DMono(Tr.t("Blocked in this thread").uppercase(), dfaint, 10, bold = true)
                denials.forEach { d ->
                    DText(d.optString("text"), dcs.onSurface, 13, lines = 4)
                    val allow = d.optJSONObject("allow")
                    if (allow != null) DBtn(allow.optString("label"), false, !busy, small = true, lines = 2) { press(allow) }
                    else if (d.optString("why_not").isNotEmpty()) DText(d.optString("why_not"), dcs.onSurfaceVariant, 12, lines = 3)
                }
            }
            DLine()
            val pending = v.optString("pending")
            if (pending.isNotEmpty()) DText(pending, dwarn, 13) else DText(Tr.t(v.optString("applies")), dcs.onSurfaceVariant, 12)
            // "Sandbox settings" is the desktop's jump; on the phone the same choices are the buttons here and Settings → Agents
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                v.list("actions").filter { it.optString("action") != "settings-page" }.forEach { a ->
                    DBtn(a.optString("label"), false, !busy, small = true, lines = 2) { press(a) }
                }
            }
        }
    }
}
