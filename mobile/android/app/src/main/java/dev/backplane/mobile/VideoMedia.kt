package dev.backplane.mobile

import android.content.Context
import android.graphics.Bitmap
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.PlayCircle
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

/** Pure video attachment helpers (unit-tested on JVM without Android framework). */
object VideoMedia {
    val VIDEO_EXTENSIONS = setOf("mp4", "mov", "m4v", "webm", "3gp", "mkv")

    fun isVideoName(name: String): Boolean {
        val dot = name.lastIndexOf('.')
        if (dot < 0 || dot == name.lastIndex) return false
        return name.substring(dot + 1).lowercase() in VIDEO_EXTENSIONS
    }

    fun isVideoMime(mime: String?): Boolean =
        mime?.lowercase()?.startsWith("video/") == true

    fun formatDurationMs(ms: Long): String {
        if (ms <= 0L) return ""
        val total = (ms + 500L) / 1000L
        val h = total / 3600L
        val m = (total % 3600L) / 60L
        val s = total % 60L
        return if (h > 0L) String.format(java.util.Locale.US, "%d:%02d:%02d", h, m, s)
        else String.format(java.util.Locale.US, "%d:%02d", m, s)
    }

    fun streamQuery(path: String): String? {
        if (path.isEmpty()) return null
        val encoded = java.net.URLEncoder.encode(path, "UTF-8").replace("+", "%20")
        return "path=$encoded&inline=1"
    }

    /** Builds the hub's ranged `/file` inline playback URL for an attached video. */
    fun streamUrl(link: String, path: String, thread: String = ""): String? {
        if (path.isEmpty()) return null
        val q = FileFetch.fileQuery(path, thread, Uri::encode) + "&inline=1"
        return Pairing.http(link, "/file", q, token = true)
    }

    /** Copies a shared video content URI into app cache so transient share-intent permissions cannot expire mid-upload. */
    fun stageSharedVideo(ctx: Context, uri: Uri): Uri? = runCatching {
        val cr = ctx.contentResolver
        var name = ""
        cr.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) name = c.getString(0).orEmpty()
        }
        if (name.isEmpty()) {
            val ext = when (cr.getType(uri)?.lowercase()) {
                "video/quicktime" -> "mov"
                "video/webm" -> "webm"
                "video/3gpp" -> "3gp"
                else -> "mp4"
            }
            name = "video-${System.currentTimeMillis()}.$ext"
        }
        val safeName = name.replace(Regex("[^A-Za-z0-9._-]"), "_").take(80)
        val dir = File(ctx.cacheDir, "shared-videos").apply { mkdirs() }
        dir.listFiles()?.filter { System.currentTimeMillis() - it.lastModified() > 3_600_000L }?.forEach { it.delete() }
        val out = File(dir, "${System.currentTimeMillis()}-$safeName")
        (cr.openInputStream(uri) ?: return null).use { input ->
            out.outputStream().use { output -> input.copyTo(output, bufferSize = 65536) }
        }
        Uri.fromFile(out)
    }.getOrNull()

    fun isVideoUri(ctx: Context, uri: Uri): Boolean {
        if (isVideoMime(ctx.contentResolver.getType(uri))) return true
        var name = uri.lastPathSegment.orEmpty()
        runCatching {
            ctx.contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) name = c.getString(0).orEmpty()
            }
        }
        return isVideoName(name)
    }
}

@Composable
internal fun VideoPlayerDialog(url: String, token: String?, file: DAttachedFile? = null, thread: String = "", onDismiss: () -> Unit) {
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            AndroidView(
                modifier = Modifier.fillMaxSize(),
                factory = { ctx ->
                    VideoView(ctx).apply {
                        val ctrl = MediaController(ctx)
                        ctrl.setAnchorView(this)
                        setMediaController(ctrl)
                        val uri = Uri.parse(url)
                        val headers = if (!token.isNullOrEmpty() && uri.scheme?.startsWith("http") == true) {
                            mapOf("Authorization" to "Bearer $token")
                        } else emptyMap()
                        setVideoURI(uri, headers)
                        setOnPreparedListener { start() }
                    }
                },
            )
            if (file != null) Box(Modifier.align(Alignment.TopStart).padding(start = 12.dp, top = 12.dp, end = 72.dp)) {
                FileActions(file, thread)
            }
            IconButton(
                onClick = onDismiss,
                modifier = Modifier.align(Alignment.TopEnd).padding(12.dp).background(Color.Black.copy(alpha = 0.6f), CircleShape),
            ) {
                Icon(Icons.Default.Close, Msg.common_remove, tint = Color.White)
            }
        }
    }
}

/** Composer thumbnail for a pending local video URI (thumbnail + play overlay + duration pill + remove). */
@Composable
internal fun PendingVideoThumb(uri: Uri, onRemove: () -> Unit) {
    val ctx = LocalContext.current
    var thumb by remember(uri) { mutableStateOf<Bitmap?>(null) }
    var duration by remember(uri) { mutableStateOf("") }
    var playing by remember { mutableStateOf(false) }

    LaunchedEffect(uri) {
        withContext(Dispatchers.IO) {
            val retriever = MediaMetadataRetriever()
            try {
                retriever.setDataSource(ctx, uri)
                val durMs = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull() ?: 0L
                duration = VideoMedia.formatDurationMs(durMs)
                thumb = retriever.getFrameAtTime(100_000L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
            } catch (_: Throwable) {
            } finally {
                runCatching { retriever.release() }
            }
        }
    }

    Box(Modifier.size(64.dp).clip(dShape).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant), dShape).clickable { playing = true }.testTag("new.pending.video")) {
        val bmp = thumb
        if (bmp != null) {
            Image(bmp.asImageBitmap(), null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
        } else {
            Icon(Icons.Default.Videocam, null, tint = dcs.onSurfaceVariant, modifier = Modifier.align(Alignment.Center).size(22.dp))
        }
        Box(Modifier.align(Alignment.Center).size(24.dp).background(Color.Black.copy(alpha = 0.62f), CircleShape), contentAlignment = Alignment.Center) {
            Icon(Icons.Default.PlayArrow, null, tint = Color.White, modifier = Modifier.size(16.dp))
        }
        if (duration.isNotEmpty()) {
            Text(
                streamed(duration),
                color = Color.White,
                fontFamily = BpMono,
                fontSize = 9.sp,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.align(Alignment.BottomEnd).padding(3.dp).background(Color.Black.copy(alpha = 0.72f), RoundedCornerShape(3.dp)).padding(horizontal = 4.dp, vertical = 1.dp),
            )
        }
        Box(Modifier.align(Alignment.TopEnd).padding(3.dp).size(18.dp).background(dcs.surfaceContainerHigh).border(BorderStroke(1.dp, dcs.outlineVariant)).clickable(onClick = onRemove).testTag("new.pending.video.remove"), contentAlignment = Alignment.Center) {
            Icon(Icons.Default.Close, Msg.common_remove, tint = dcs.onSurface, modifier = Modifier.size(12.dp))
        }
    }

    if (playing) {
        VideoPlayerDialog(uri.toString(), token = null) { playing = false }
    }
}

/** Interactive video chip for message bubbles and composer strips: tap to play in `VideoPlayerDialog`. */
@Composable
internal fun VideoChip(file: DAttachedFile, modifier: Modifier = Modifier, thread: String = "", remove: (() -> Unit)? = null) {
    var playing by remember { mutableStateOf(false) }
    val link = DataClient.link
    val playUrl = remember(link, file.path, thread) { link?.let { VideoMedia.streamUrl(it, file.path, thread) } }
    val token = remember(link) { link?.let { Pairing.token(it) } }

    Row(
        modifier
            .clip(dShape)
            .background(dcs.surfaceContainerHigh)
            .border(BorderStroke(1.dp, dcs.outlineVariant), dShape)
            .clickable(enabled = playUrl != null) { playing = true }
            .padding(start = 8.dp, end = if (remove == null) 10.dp else 2.dp)
            .heightIn(min = 36.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Default.PlayCircle, null, tint = dcs.primary, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(6.dp))
        DMono(file.name, dcs.onSurface, 12, Modifier.widthIn(max = 200.dp))
        if (remove != null) {
            Box(Modifier.size(32.dp).clickable(onClick = remove).testTag("thread.pending.file.remove"), contentAlignment = Alignment.Center) {
                Icon(Icons.Default.Close, Msg.common_remove, tint = dcs.onSurfaceVariant, modifier = Modifier.size(14.dp))
            }
        }
    }

    if (playing && playUrl != null) {
        VideoPlayerDialog(playUrl, token, file, thread) { playing = false }
    }
}
