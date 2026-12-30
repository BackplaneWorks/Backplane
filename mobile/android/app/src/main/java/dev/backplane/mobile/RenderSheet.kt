package dev.backplane.mobile

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.json.JSONObject

internal fun renderBoard(tab: String, target: String?, selected: String?, fallback: String?): String? {
    if (tab !in listOf("Board", "3D", "Split")) return null
    return listOfNotNull(target?.takeIf { tab == "Board" }, selected, fallback).firstOrNull { it.isNotEmpty() }.orEmpty()
}

internal fun rendering(phase: String) = phase in setOf(
    "prepare", "geometry", "parts", "maps", "solder", "cached", "render", "samples", "denoise", "encode"
)

internal fun renderFraction(step: Int, total: Int): Float? =
    if (step > 0 && total > 0) (step.toFloat() / total).coerceAtMost(1f) else null

internal fun renderStandinsText(
    standins: JSONObject?,
    format: (Int, String) -> String = { n, parts -> Msg.sexcrandr_standins(n, parts) }
): String? {
    if (standins == null) return null
    val count = standins.optInt("count", 0)
    if (count <= 0) return null
    val arr = standins.optJSONArray("refs")
    val refs = if (arr != null) List(arr.length()) { arr.optString(it) }.filter { it.isNotEmpty() } else emptyList()
    val parts = refs.joinToString(", ") + if (count > refs.size) "…" else ""
    return format(count, parts)
}

private fun label(value: String) = when (value) {
    "prepare" -> Msg.sexcrandr_starting
    "geometry" -> Msg.sexcrandr_geometry
    "parts" -> Msg.sexcrandr_parts
    "maps" -> Msg.sexcrandr_maps
    "solder" -> Msg.sexcrandr_solder
    "cached" -> Msg.sexcrandr_cached
    "render", "samples" -> Msg.sexcrandr_phone_render
    "board" -> Msg.android_viewer_noboard
    "" -> Msg.sexcrandr_phone_default
    "unavailable" -> Msg.sexcrandr_phone_unavailable
    "busy" -> Msg.sexcrandr_phone_busy
    "denoise" -> Msg.sexcrandr_phone_denoise
    "encode" -> Msg.sexcrandr_phone_encode
    "download" -> Msg.sexcrandr_phone_download
    "deferred" -> Msg.sexcrandr_phone_deferred
    "pathtrace" -> Msg.sexcrandr_phone_pathtrace
    "hero" -> Msg.sexcrandr_phone_hero
    "closeup" -> Msg.sexcrandr_phone_closeup
    "corner" -> Msg.sexcrandr_phone_corner
    "edge" -> Msg.sexcrandr_phone_edge
    "top" -> Msg.sexcrandr_phone_top
    "bottom" -> Msg.sexcrandr_phone_bottom
    "front" -> Msg.sexcrandr_phone_front
    "back" -> Msg.sexcrandr_phone_back
    "left" -> Msg.sexcrandr_phone_left
    "right" -> Msg.sexcrandr_phone_right
    else -> Msg.sexcrandr_phone_error
}

@Composable internal fun RenderHeader(thread: String, pcb: String, supported: Boolean) {
    var open by remember { mutableStateOf(false) }
    val enabled = supported && pcb.isNotEmpty()
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        if (!enabled) DText(if (pcb.isEmpty()) Msg.android_viewer_noboard else Msg.sexcrandr_phone_unavailable,
            size = 12, modifier = Modifier.weight(1f)) else Spacer(Modifier.weight(1f))
        DBtn(Msg.sexcrandr_phone_title, false, enabled, Modifier.testTag("viewer.sexcrandr"), small = true) { open = true }
    }
    if (open) RenderSheet(thread, pcb) { open = false }
}

@Composable private fun RenderMenu(title: String, values: List<String>, value: String, lights: Boolean = false, set: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    fun display(id: String) = if (lights && id.isNotEmpty()) id.replace('_', ' ') else label(id)
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        DText(title, modifier = Modifier.weight(1f))
        Box {
            TextButton(onClick = { open = true }) { Text(display(value)) }
            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                values.forEach { id ->
                    DropdownMenuItem(text = { Text(display(id)) }, onClick = { set(id); open = false })
                }
            }
        }
    }
}

private fun JSONObject.choices(key: String): List<String> {
    val values = optJSONArray(key) ?: return emptyList()
    return List(values.length()) { values.getString(it) }
}

@Composable private fun RenderSheet(thread: String, pcb: String, close: () -> Unit) {
    var options by remember { mutableStateOf<JSONObject?>(null) }
    var phase by remember { mutableStateOf("prepare") }
    var progress by remember { mutableStateOf<Float?>(null) }
    var mode by remember { mutableStateOf("pathtrace") }
    var shot by remember { mutableStateOf("hero") }
    var hdri by remember { mutableStateOf("") }
    var high by remember { mutableStateOf(true) }
    var result by remember { mutableStateOf<ByteArray?>(null) }
    var changedRevision by remember { mutableStateOf<String?>(null) }
    var revision by remember { mutableStateOf<String?>(null) }
    var standinsNote by remember { mutableStateOf<String?>(null) }
    var request by remember { mutableIntStateOf(0) }
    val name = pcb.substringAfterLast('/').substringAfterLast('\\').substringBeforeLast('.') + "-" + shot + ".png"
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val shares = LocalShares.current
    var saveFailed by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf<ByteArray?>(null) }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("image/png")) { uri ->
        val bytes = saving
        saving = null
        if (uri != null && bytes != null) scope.launch {
            saveFailed = withContext(Dispatchers.IO) {
                runCatching { requireNotNull(context.contentResolver.openOutputStream(uri)).use { it.write(bytes) } }.isFailure
            }
        }
    }

    // Only a displayed render watches the board. Leaving the sheet or
    // returning to the preset picker cancels this effect.
    LaunchedEffect(revision, request) {
        val expected = revision ?: return@LaunchedEffect
        while (isActive) {
            delay(900)
            snapshotFlow { DataClient.foreground && DataClient.conn == DataClient.Conn.ONLINE }.first { it }
            val reply = runCatching {
                DataClient.call("sexcrandr.pane", JSONObject().put("thread", thread)
                    .put("pcb", pcb).put("action", "revision").put("revision", expected))
            }.getOrNull() ?: continue
            ensureActive()
            if (!DataClient.foreground) continue
            when (reply.optString("phase")) {
                "board" -> { result = null; standinsNote = null; phase = "board"; revision = "" }
                "changed" -> { changedRevision = reply.optString("revision").takeIf { it.isNotBlank() }; request++; break }
                "unavailable" -> break
            }
        }
    }

    LaunchedEffect(request) {
        val previous = revision
        val attempted = changedRevision
        changedRevision = null
        revision = null
        var job = ""
        suspend fun call(action: String): JSONObject {
            val p = JSONObject().put("thread", thread).put("pcb", pcb).put("action", action)
            if (job.isNotEmpty()) p.put("job", job)
            if (action == "start") p.put("mode", mode).put("shot", shot).put("hdri", hdri).put("high", high)
            return DataClient.call("sexcrandr.pane", p)
        }
        try {
            phase = "prepare"
            progress = null
            saveFailed = false
            if (options == null) {
                val reply = call("status")
                phase = reply.getString("phase")
                if (phase == "ready") options = reply
                return@LaunchedEffect
            }
            var state = call("start")
            job = state.optString("job")
            while (true) {
                phase = state.getString("phase")
                progress = renderFraction(state.optInt("step"), state.optInt("total"))
                if (!rendering(phase)) break
                require(job.isNotBlank())
                delay(300)
                state = call("poll")
            }
            if (phase == "done") {
                val note = renderStandinsText(state.optJSONObject("standins"))
                phase = "download"
                val path = state.getString("blob")
                result = requireNotNull(withContext(Dispatchers.IO) { DataClient.httpGetBlob(path) })
                standinsNote = note
                phase = "done"
                revision = state.optString("revision").takeIf { it.isNotBlank() }
            } else if (previous != null && phase in listOf("busy", "failed", "board")) {
                result = null
                standinsNote = null
                revision = if (phase == "failed") attempted ?: previous else previous
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            phase = "failed"
            result = null
            standinsNote = null
            revision = attempted ?: previous
        } finally {
            if (job.isNotBlank()) withContext(NonCancellable) { runCatching { call("cancel") } }
        }
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    DText(Msg.sexcrandr_phone_title, size = 18, bold = true, modifier = Modifier.weight(1f))
                    TextButton(onClick = close) { Text(Msg.common_close) }
                }
                val bytes = result
                val presets = options
                when {
                    bytes != null -> {
                        ZoomPic(bytes, Modifier.weight(1f).fillMaxWidth().testTag("sexcrandr.image"), zoomKey = pcb)
                        standinsNote?.let { note ->
                            DText(note, size = 12, modifier = Modifier.fillMaxWidth().testTag("sexcrandr.standins"))
                        }
                        if (!DataClient.streamer) {
                            @OptIn(ExperimentalLayoutApi::class)
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                DBtn(Msg.common_save, true) { saving = bytes; save.launch(name) }
                                // Android shares image bytes through a readable content URI.
                                FileCopyButton(bytes, imageType = "image/png") {
                                    clipboardSnapshot(it, "render.png", bytes)
                                }
                                DBtn(Msg.android_files_share, false) {
                                    shares.send(name, { result === bytes }) { bytes.inputStream() }
                                }
                            }
                            if (saveFailed) DText(Msg.sexcrandr_phone_savefailed, dcs.error)
                        }
                        if (phase == "done") DBtn(Msg.sexcrandr_phone_mode, false) { revision = null; result = null; standinsNote = null; phase = "ready" }
                    }
                    rendering(phase) || phase == "download" -> {
                        Spacer(Modifier.weight(1f))
                        val fraction = progress
                        if (fraction != null) LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
                        else LinearProgressIndicator(Modifier.fillMaxWidth())
                        DText(label(phase), modifier = Modifier.testTag("sexcrandr.progress"))
                        Spacer(Modifier.weight(1f))
                    }
                    presets != null -> Column(Modifier.verticalScroll(rememberScrollState())) {
                        DText(pcb.substringAfterLast('/').substringAfterLast('\\'), bold = true)
                        RenderMenu(Msg.sexcrandr_phone_mode, presets.choices("modes"), mode) { mode = it }
                        RenderMenu(Msg.sexcrandr_phone_shot, presets.choices("shots"), shot) { shot = it }
                        RenderMenu(Msg.sexcrandr_phone_hdri, presets.choices("hdris"), hdri, true) { hdri = it }
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            DText(Msg.sexcrandr_phone_high, modifier = Modifier.weight(1f))
                            Switch(checked = high, onCheckedChange = { high = it })
                        }
                        if (phase != "ready") DText(label(phase), dcs.error)
                        DBtn(Msg.native_image_render, true, modifier = Modifier.fillMaxWidth().testTag("sexcrandr.render")) { request++ }
                    }
                    else -> {
                        DText(label(phase), dcs.error)
                        DBtn(Msg.tools_retry, false) { request++ }
                    }
                }
            }
        }
    }
}
