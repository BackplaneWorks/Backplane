package dev.backplane.mobile

import androidx.compose.ui.draw.clip
import android.content.ContentValues
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import kotlinx.coroutines.ensureActive
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import java.io.File
import java.io.IOException
import java.text.BreakIterator
import java.util.concurrent.TimeUnit

// Downloads of files on the hub's machine (docs/file-links.md): a file a reply names (`/file?path=`), a share (`/s/<token>/<name>`) or a Files row
// (`/files/get`), over HTTP on the hub the app is connected to, with the device's token. Streamed into `<name>.part` in the app's cache, never held in
// memory; after a dropped connection it goes on from where it stopped (FileFetch: Range and If-Range, 206 appends, 200 starts over). When it is whole it
// is saved to Downloads if possible. Even a cache-only row offers Open (ACTION_VIEW on its FileProvider address) and Share.
data class DownloadRow(val key: String, val name: String, val have: Long, val total: Long, val state: State, val note: String = "", val file: File? = null, val folder: String = "", val storage: Storage = Storage.CACHE, val hub: String = "") {
    enum class State { RUN, DONE, FAIL }
    enum class Storage { CACHE, APP, PUBLIC }

    internal fun completeDownload(done: File, save: (File) -> Storage): DownloadRow {
        val storage = runCatching { save(done) }.getOrDefault(Storage.CACHE)
        val size = done.length()
        return copy(have = size, total = size, state = State.DONE, file = done, storage = storage)
    }

    // Resolve the outcome in the current language. A folder can itself be named like a status.
    internal val status: String get() = when (state) {
        State.RUN -> ""
        State.FAIL -> Tr.t(note).ifBlank { Msg.files_download_failed }
        State.DONE -> when (storage) {
            Storage.PUBLIC -> Msg.android_download_saved
            Storage.APP -> Msg.android_files_saved
            Storage.CACHE -> Msg.gpui_imp_could_not_save_the_file
        }
    }
    internal val folderLabel get() = if (folder.isEmpty()) "" else Msg.gpui_c_boards_folder(folder)
    val fill: Float get() = if (total > 0) (have.toFloat() / total).coerceIn(0f, 1f) else 0f
}

// Only the parent of a Files path. A request key can contain a share credential.
internal fun projectDownloadFolder(path: String) = path.substringBeforeLast('/', "").substringAfterLast('/')

// Reserve the end (e.g. "D - rev 19") before ellipsizing the prefix. Split at a character boundary.
internal fun downloadFolderTail(folder: String): String {
    val chars = BreakIterator.getCharacterInstance()
    chars.setText(folder)
    chars.last()
    val start = chars.next(-10)
    return if (start > 0) folder.substring(start) else ""
}

/** Pre-Android 10 has no MediaStore Downloads collection to allocate unique names. */
internal fun saveAppDownload(dir: File, source: File) {
    var file = File(dir, source.name)
    var index = 2
    val ext = source.extension.let { if (it.isEmpty()) "" else ".$it" }
    while (!file.createNewFile()) {
        file = File(dir, "${source.nameWithoutExtension} (${index++})$ext")
    }
    try {
        source.inputStream().use { input -> file.outputStream().use { input.copyTo(it) } }
    } catch (e: Exception) {
        file.delete()
        throw e
    }
}

object Downloads {
    val rows = mutableStateListOf<DownloadRow>()
    private val jobs = HashMap<String, Job>()
    private val http = OkHttpClient.Builder().connectTimeout(20, TimeUnit.SECONDS).readTimeout(60, TimeUnit.SECONDS).build()
    private var ctx: Context? = null
    private const val BUF = 256 shl 10

    /** A file a reply names: `/file?path=` (and `thread=` for a thread on another machine). */
    fun file(ctx: Context, f: DFileLink, thread: String) =
        start(ctx, "/file", FileFetch.fileQuery(f.path, thread, Uri::encode), f.name.ifEmpty { f.path.substringAfterLast('/') }, f.size)
    /** A share written in a message: its own address, no query. */
    fun share(ctx: Context, route: String) = start(ctx, route, "", FileFetch.shareName(route), -1)
    /** A file of the Files tab: `/files/get` (the tab's own containment). */
    fun project(ctx: Context, thread: String, path: String) =
        start(ctx, "/files/get", "thread=" + Uri.encode(thread) + "&path=" + Uri.encode(path), path.substringAfterLast('/'), -1, projectDownloadFolder(path))

    private val asks = HashMap<String, Pair<String, String>>()
    private fun dirOf(c: Context, key: String) = File(File(c.cacheDir, "downloads"),
        java.security.MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).take(16).joinToString("") { "%02x".format(it) })

    fun start(c: Context, route: String, query: String, given: String, size: Long, folder: String = "") {
        ctx = c.applicationContext
        val name = FileFetch.safeName(given)
        val hub = DataClient.hubAddr
        val key = "$hub $route?$query"
        if (jobs[key]?.isActive == true) return
        asks[key] = route to query
        val row = DownloadRow(key, name, 0, size, DownloadRow.State.RUN, folder = folder, hub = hub)
        put(row)
        // a cancelled run of the same file finishes its last write before this one measures the part
        val before = stopping.remove(key)
        jobs[key] = DataClient.scope.launch { before?.join(); run(c.applicationContext, row, route, query) }
    }
    private val stopping = HashMap<String, Job>()

    fun cancel(key: String) {
        jobs.remove(key)?.let { j -> j.cancel(); stopping[key] = j; j.invokeOnCompletion { DataClient.scope.launch { if (stopping[key] === j) stopping.remove(key) } } }
        rows.removeAll { it.key == key }
    }
    fun dismiss(key: String) { if (jobs[key]?.isActive != true) rows.removeAll { it.key == key } }
    fun retry(key: String) { val r = rows.firstOrNull { it.key == key } ?: return; val c = ctx ?: return
        if (r.hub != DataClient.hubAddr) return
        val (route, query) = asks[key] ?: return; start(c, route, query, r.name, r.total, r.folder) }

    private fun put(r: DownloadRow) { val i = rows.indexOfFirst { it.key == r.key }; if (i >= 0) rows[i] = r else rows.add(r) }
    private suspend fun show(r: DownloadRow) = withContext(Dispatchers.Main) { put(r) }

    suspend fun clipboardFile(c: Context, file: DAttachedFile, thread: String): File? {
        val row = DownloadRow(java.util.UUID.randomUUID().toString(), FileFetch.safeName(file.name), 0, -1, DownloadRow.State.RUN, hub = DataClient.hubAddr)
        return run(c, row, "/file", FileFetch.fileQuery(file.path, thread, Uri::encode), clipboard = true).file
    }

    fun copy(c: Context, f: File, imageType: String? = null) {
        val content = uri(c, f)
        val clip = if (imageType == null) ClipData.newUri(c.contentResolver, f.name, content)
            else ClipData(f.name, arrayOf(imageType), ClipData.Item(content))
        c.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
    }

    private suspend fun run(c: Context, row: DownloadRow, route: String, query: String, clipboard: Boolean = false): DownloadRow {
        val key = row.key; val name = row.name; val size = row.total
        // the file and its part in a folder of their own, the tag beside it: no name the hub sends can be the tag's
        val dir = dirOf(c, key); val files = File(dir, "f"); val part = File(files, "$name.part"); val tagFile = File(dir, "etag")
        val out = withContext(Dispatchers.IO) {
            files.mkdirs(); dir.setLastModified(System.currentTimeMillis()); sweep(c)
            val where = {
                DataClient.link?.takeIf { Pairing.key(it) == row.hub }?.let { l -> Pairing.http(l, route, query, token = false)?.toHttpUrlOrNull()
                    // an address that no longer asks for the route (it climbed out of it) is never asked
                    ?.takeIf { FileFetch.sameRoute(it.encodedPath, route, Pairing.basePath(l)) }
                    ?.let { FileFetchRun.Where(it.toString(), if (FileFetch.isShare(route) && !Pairing.isRelayHub(l)) null else Pairing.token(l)) } }
            }
            when (val r = FileFetchRun.fetch(http, where, part, tagFile, size, Msg.android_link_offline, Msg.android_link_failed, { have, total -> if (!clipboard) show(row.copy(have = have, total = total)) })) {
                is FileFetchRun.Out.Fail -> row.copy(have = if (part.exists()) part.length() else 0, state = DownloadRow.State.FAIL, note = r.why)
                is FileFetchRun.Out.Whole -> {
                    val done = File(files, name); done.delete()
                    if (!part.renameTo(done)) row.copy(have = part.length(), state = DownloadRow.State.FAIL, note = Msg.android_link_failed)
                    else {
                        tagFile.delete()
                        if (clipboard) row.copy(file = done, state = DownloadRow.State.DONE)
                        else row.completeDownload(done) { saveToDownloads(c, it) }
                    }
                }
            }
        }
        if (!clipboard) withContext(Dispatchers.Main) { if (jobs.containsKey(key)) { put(out); jobs.remove(key) } }
        return out
    }

    /** Older downloads in the cache go after a day (never one running: each touches its folder as it starts). */
    private suspend fun sweep(c: Context) {
        val day = System.currentTimeMillis() - 86_400_000L
        val live = withContext(Dispatchers.Main) { (jobs.keys + stopping.keys).map { dirOf(c, it) }.toSet() }
        File(c.cacheDir, "downloads").listFiles()?.forEach { d -> if (d !in live && d.lastModified() < day) d.deleteRecursively() }
    }

    private fun mime(name: String): String {
        val ext = name.substringAfterLast('.', "").lowercase()
        if (ext == "pdf") return "application/pdf"
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    /** A copy in the phone's Downloads: MediaStore from Android 10, the app's own Downloads folder before it. */
    private fun saveToDownloads(c: Context, f: File): DownloadRow.Storage {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val cr = c.contentResolver
            val v = ContentValues().apply { put(MediaStore.Downloads.DISPLAY_NAME, f.name); put(MediaStore.Downloads.MIME_TYPE, mime(f.name)); put(MediaStore.Downloads.IS_PENDING, 1) }
            val u = cr.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v) ?: throw IOException("no Downloads")
            try {
                cr.openOutputStream(u)?.use { o -> f.inputStream().use { it.copyTo(o, BUF) } } ?: throw IOException("no Downloads")
                val published = cr.update(u, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
                if (published != 1) throw IOException("no Downloads")
                return DownloadRow.Storage.PUBLIC
            } catch (e: Exception) { cr.delete(u, null, null); throw e }
        } else {
            val d = c.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: throw IOException("no Downloads")
            saveAppDownload(d, f)
            return DownloadRow.Storage.APP
        }
    }

    private fun uri(c: Context, f: File): Uri = androidx.core.content.FileProvider.getUriForFile(c, c.packageName + ".files", f)
    fun open(c: Context, r: DownloadRow) {
        val f = r.file ?: return
        val u = uri(c, f)
        val i = Intent(Intent.ACTION_VIEW).setDataAndType(u, mime(f.name))
            .apply { clipData = android.content.ClipData.newRawUri(f.name, u) }
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        val chooser = Intent.createChooser(i, f.name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        runCatching { c.startActivity(chooser) }.onFailure { DataClient.say(Msg.android_download_noapp) }
    }
    internal fun send(c: Context, f: File) = runCatching {
        val u = uri(c, f)
        val i = Intent(Intent.ACTION_SEND).setType(mime(f.name)).putExtra(Intent.EXTRA_STREAM, u)
            .apply { clipData = android.content.ClipData.newRawUri(f.name, u) }
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        val chooser = Intent.createChooser(i, f.name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        c.startActivity(chooser)
    }.isSuccess
}

internal val LocalShares = staticCompositionLocalOf<ShareRequests> { error("Missing share scope") }

@Composable
internal fun rememberShares(): ShareRequests {
    val scope = rememberCoroutineScope()
    val ctx = LocalContext.current
    val window = LocalWindowInfo.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val shares = remember(scope, ctx, window, lifecycle) {
        ShareRequests(scope, { ctx.cacheDir },
            foreground = { lifecycle.currentState == Lifecycle.State.RESUMED && window.isWindowFocused },
            failed = { DataClient.say(Msg.android_failed_generic) },
            handoff = { Downloads.send(ctx, it) })
    }
    // In split screen a window can lose focus without an activity pause.
    LifecycleResumeEffect(shares, window.isWindowFocused) { onPauseOrDispose { shares.cancel() } }
    return shares
}

// The strip survives page changes and closing a preview. Cancel on disposal and
// re-read the navigation state at handoff in case Back ran before recomposition.
@Composable
internal fun ShareOrigin(read: () -> Any?) {
    val shares = LocalShares.current
    val origin = read()
    DisposableEffect(shares, origin) {
        val leave = shares.enter { read() == origin }
        onDispose(leave)
    }
}

private fun mb(n: Long) = when { n < 0 -> "?"; n < 1024 -> "$n B"; n < 1 shl 20 -> "${n / 1024} KB"; else -> String.format("%.1f MB", n / 1048576.0) }

/** The downloads under way and just done, over the screen's foot: each with its progress, then Open and Share, or the hub's words and Retry. */
@Composable
fun BoxScope.DownloadStrip() {
    val rows = Downloads.rows.filter { it.hub == DataClient.hubAddr }
    if (rows.isEmpty()) return
    val ctx = LocalContext.current
    val shares = LocalShares.current
    Column(Modifier.align(Alignment.BottomCenter).padding(bottom = 118.dp, start = 12.dp, end = 12.dp).fillMaxWidth().clip(dShapeCard).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant), dShapeCard).testTag("downloads")) {
        rows.forEach { r ->
            Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp).testTag("download.${r.name}")) {
                Text(streamed(r.name), Modifier.fillMaxWidth(), color = dcs.onSurface, fontFamily = BpMono, fontSize = 12.sp, maxLines = 1)
                @OptIn(ExperimentalLayoutApi::class)
                FlowRow(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    when (r.state) {
                        DownloadRow.State.RUN -> { DMono(if (r.total > 0) Msg.android_download_of(mb(r.have), mb(r.total)) else mb(r.have)); Spacer(Modifier.width(10.dp)); DBtn(Msg.common_cancel, false, modifier = Modifier.testTag("download.cancel")) { Downloads.cancel(r.key) } }
                        DownloadRow.State.DONE -> {
                            DBtn(Msg.android_open, true, modifier = Modifier.testTag("download.open")) { shares.cancel(); Downloads.open(ctx, r) }; Spacer(Modifier.width(6.dp))
                            FileCopyButton(r) { r.file }
                            Spacer(Modifier.width(6.dp))
                            DBtn(Msg.android_download_share, false, modifier = Modifier.testTag("download.share")) {
                                r.file?.let { f -> shares.send(f.name, { r.hub == DataClient.hubAddr && Downloads.rows.any { it === r } }) { f.inputStream() } }
                            }; Spacer(Modifier.width(6.dp))
                            DBtn("✕", false, modifier = Modifier.testTag("download.close")) { Downloads.dismiss(r.key); shares.cancelIfStale() }
                        }
                        DownloadRow.State.FAIL -> {
                            DBtn(Msg.android_download_retry, false, modifier = Modifier.testTag("download.retry")) { Downloads.retry(r.key) }; Spacer(Modifier.width(6.dp))
                            DBtn("✕", false, modifier = Modifier.testTag("download.close")) { Downloads.dismiss(r.key) }
                        }
                    }
                }
                if (r.state == DownloadRow.State.RUN) Box(Modifier.fillMaxWidth().padding(top = 6.dp).height(3.dp).background(dcs.outlineVariant)) { Box(Modifier.fillMaxWidth(r.fill).fillMaxHeight().background(dcs.primary).testTag("download.bar")) }
                val status = r.status
                if (status.isNotEmpty()) {
                    val error = r.state == DownloadRow.State.FAIL || r.storage == DownloadRow.Storage.CACHE
                    DText(status, if (error) dcs.error else dcs.onSurface, 12, Modifier.padding(top = 4.dp),
                        bold = true, lines = if (r.state == DownloadRow.State.FAIL) 3 else Int.MAX_VALUE)
                }
                val folder = r.folderLabel
                if (folder.isNotEmpty()) {
                    val tail = remember(r.folder) { downloadFolderTail(r.folder) }
                    if (tail.isEmpty()) DMono(folder)
                    else Row(Modifier.clearAndSetSemantics { text = AnnotatedString(folder) }) {
                        DMono(folder.removeSuffix(tail), modifier = Modifier.weight(1f, fill = false))
                        DMono(tail)
                    }
                }
            }
        }
    }
}

internal suspend fun clipboardSnapshot(ctx: Context, name: String, bytes: ByteArray): File =
    withContext(Dispatchers.IO) { bytes.inputStream().use { shareSnapshot(ctx.cacheDir, name, it) } }

@Composable
internal fun FileCopyButton(key: Any, imageType: String? = null, load: suspend (Context) -> File?) {
    val ctx = LocalContext.current
    androidx.compose.runtime.key(key) {
        val scope = rememberCoroutineScope()
        var status by remember { mutableStateOf("") }
        DBtn(status.ifEmpty { Msg.common_copy }, false, enabled = status.isEmpty(), modifier = Modifier.testTag("file.copy")) {
            status = "…"
            scope.launch {
                val ok = runCatching {
                    val file = checkNotNull(load(ctx))
                    ensureActive()
                    Downloads.copy(ctx, file, imageType)
                }.isSuccess
                status = if (ok) Msg.android_copied else Msg.gpui_f_note_notcopied
                kotlinx.coroutines.delay(1500)
                status = ""
            }
        }
    }
}

@Composable
internal fun PictureCopy(bytes: ByteArray) {
    FileCopyButton(bytes) { c ->
        val format = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
        android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, format)
        val extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(format.outMimeType) ?: "png"
        clipboardSnapshot(c, "image.$extension", bytes)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun FileActions(file: DAttachedFile, thread: String) {
    val ctx = LocalContext.current
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        DBtn(Msg.android_download_button, false) {
            Downloads.file(ctx, DFileLink(file.path, file.name, -1, "download"), thread)
        }
        FileCopyButton(file) { Downloads.clipboardFile(it, file, thread) }
    }
}
