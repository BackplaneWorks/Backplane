package dev.backplane.mobile

import java.io.File
import java.io.InputStream
import okhttp3.OkHttpClient
import okhttp3.Request
import okio.ByteString.Companion.encodeUtf8

internal object SolidEngine {
    private val asset = Regex("/solidcraft-web/solidcraft-web-[a-f0-9]+_bg\\.wasm")
    private val downloadPrefix = "download-${java.util.UUID.randomUUID()}-"
    private val http by lazy {
        OkHttpClient.Builder().followRedirects(false).followSslRedirects(false).build()
    }

    class Engine(private val file: File, val length: Long) {
        val stream: InputStream = file.inputStream().buffered(262_144)
        // Only discard the version served to the page that failed to start.
        fun bootFailed() { runCatching { file.delete() } }
    }

    // Called on WebView's request thread. Construct the request from the paired
    // origin, never from a host supplied by the document.
    fun open(dir: File, origin: String, url: String, token: String,
             space: () -> Long = { dir.usableSpace }): Engine? {
        val suffix = url.removePrefix(origin)
        if (token.isEmpty() || !url.startsWith(origin) || !asset.matches(suffix)) return null
        val key = url.encodeUtf8().sha256().hex() + "-"
        return runCatching {
            val folder = File(dir, "solid-engine")
            folder.mkdirs()
            // A killed app cannot close its stream. Leave this process’s other panes alone.
            folder.listFiles()?.filter { it.name.endsWith(".tmp") && !it.name.startsWith(downloadPrefix) }?.forEach { it.delete() }
            folder.listFiles()?.firstOrNull { it.name.startsWith(key) }?.let { file ->
                val size = file.name.removePrefix(key).toLongOrNull()
                if (size != null && size > 0 && file.length() == size) return Engine(file, size)
                file.delete()
            }
            if (space() < RESERVE) return null
            val request = Request.Builder().url(origin + suffix).header("Authorization", "Bearer $token").build()
            http.newCall(request).execute().use { response ->
                val length = response.header("X-Uncompressed-Length")?.toLongOrNull()
                val body = response.body
                if (response.code != 200 || response.header("Content-Type") != "application/wasm" ||
                    length == null || length <= 0 || length > space() - RESERVE || body == null ||
                    (body.contentLength() >= 0 && body.contentLength() != length)) return null

                // WebView 113 can stop reading partway through a network-backed
                // response. Only hand it a file after checking the gzip trailer.
                val target = File(folder, key + length)
                val tmp = File.createTempFile(downloadPrefix, ".tmp", folder)
                try {
                    val input = body.byteStream()
                    val block = ByteArray(65536)
                    tmp.outputStream().buffered(block.size).use { out ->
                        var left = length
                        while (left > 0) {
                            val n = input.read(block, 0, minOf(left, block.size.toLong()).toInt())
                            if (n <= 0) return null
                            out.write(block, 0, n)
                            left -= n
                        }
                        if (input.read() != -1) return null
                    }
                    synchronized(SolidEngine) {
                        if (tmp.length() != length || !tmp.renameTo(target)) return null
                        folder.listFiles()?.forEach {
                            if (it != target && !it.name.endsWith(".tmp")) it.delete()
                        }
                        Engine(target, length)
                    }
                } finally {
                    tmp.delete()
                }
            }
        }.getOrNull()
    }

    private const val RESERVE = 32L * 1024 * 1024
}
