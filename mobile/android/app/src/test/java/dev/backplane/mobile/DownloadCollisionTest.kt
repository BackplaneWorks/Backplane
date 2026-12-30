package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

class DownloadCollisionTest {
    @Test fun downloadCollision() {
        val src = File("src/main/java/dev/backplane/mobile/Downloads.kt").readText()
        assertFalse(src.contains("f.copyTo(File(d, f.name), overwrite = true)"))
        val dir = java.nio.file.Files.createTempDirectory("download").toFile()
        try {
            val source = dir.resolve("cache").also { it.mkdir() }.resolve("part.csv")
            source.writeText("A")
            saveAppDownload(dir, source)
            source.writeText("B")
            saveAppDownload(dir, source)
            assertEquals("A", dir.resolve("part.csv").readText())
            assertEquals("B", dir.resolve("part (2).csv").readText())
        } finally { dir.deleteRecursively() }
    }
}
