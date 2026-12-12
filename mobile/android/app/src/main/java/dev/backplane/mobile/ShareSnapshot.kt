package dev.backplane.mobile

import java.io.ByteArrayInputStream
import java.io.DataInputStream
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.StandardOpenOption

private const val SHARE_BUFFER = 256 shl 10

/** FileProvider grants a path. Give each chooser its own folder, even if it is cancelled
 * or a previous recipient has not opened the stream yet. The leaf is the display name. */
internal fun shareSnapshot(cacheDir: File, name: String, input: InputStream, previous: File? = null, checkActive: () -> Unit = {}): File {
    val root = File(cacheDir, "downloads")
    root.mkdirs()
    // Siblings of the download folders, so Downloads.sweep ages each one independently.
    // Also expire them on shares alone, without touching downloads in progress.
    val day = System.currentTimeMillis() - 86_400_000L
    root.listFiles()?.forEach { if (it.name.startsWith("share-") && it.lastModified() < day) it.deleteRecursively() }

    val dir = Files.createTempDirectory(root.toPath(), "share-").toFile()
    try {
        val file = File(dir, FileFetch.safeName(name))
        val buffer = ByteArray(SHARE_BUFFER)
        // Repeated choosers can share storage, never the URI. Link only an identical,
        // immutable snapshot, never the download itself. Some filesystems disallow links.
        if (previous?.name == file.name && previous.isFile && sameBytes(input, previous, buffer, checkActive)) {
            if (runCatching { Files.createLink(file.toPath(), previous.toPath()) }.isSuccess) return file
        }
        Files.newOutputStream(file.toPath(), StandardOpenOption.CREATE_NEW).use { out ->
            while (true) {
                checkActive()
                val n = input.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
            }
        }
        return file
    } catch (e: Exception) {
        dir.deleteRecursively()
        throw e
    }
}

// Rewind the same pinned stream for the copy if the contents differ or linking fails.
private fun sameBytes(input: InputStream, previous: File, buffer: ByteArray, checkActive: () -> Unit): Boolean {
    if (input !is FileInputStream && input !is ByteArrayInputStream) return false
    val channel = (input as? FileInputStream)?.channel
    val start = channel?.position()
    if (channel == null) input.mark(0)
    try {
        val other = ByteArray(buffer.size)
        DataInputStream(previous.inputStream()).use { prior ->
            while (true) {
                checkActive()
                val n = input.read(buffer)
                if (n < 0) return prior.read() < 0
                prior.readFully(other, 0, n)
                if (!buffer.contentEquals(other)) return false
            }
        }
    } catch (_: IOException) {
        return false
    } finally {
        if (channel != null) channel.position(checkNotNull(start)) else input.reset()
    }
}
