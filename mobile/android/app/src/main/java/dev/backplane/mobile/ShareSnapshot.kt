package dev.backplane.mobile

import java.io.File
import java.io.InputStream
import java.nio.file.Files

/** FileProvider grants a path. Give each chooser its own folder, even if it is cancelled
 * or a previous recipient has not opened the stream yet. The leaf is the display name. */
internal fun shareSnapshot(cacheDir: File, name: String, input: InputStream): File {
    val root = File(cacheDir, "downloads")
    root.mkdirs()
    // Siblings of the download folders, so Downloads.sweep ages each one independently.
    // Also expire them on shares alone, without touching downloads in progress.
    val day = System.currentTimeMillis() - 86_400_000L
    root.listFiles()?.forEach { if (it.name.startsWith("share-") && it.lastModified() < day) it.deleteRecursively() }

    val dir = Files.createTempDirectory(root.toPath(), "share-").toFile()
    try {
        val file = File(dir, FileFetch.safeName(name))
        file.outputStream().use { input.copyTo(it, 256 shl 10) }
        return file
    } catch (e: Exception) {
        dir.deleteRecursively()
        throw e
    }
}
