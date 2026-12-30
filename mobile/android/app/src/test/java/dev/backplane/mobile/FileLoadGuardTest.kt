package dev.backplane.mobile

import java.io.File
import org.junit.Assert.*
import org.junit.Test

// Like PictureAskTest, inspect Android-only call sites that cannot run on the local JVM.
class FileLoadGuardTest {
    @Test fun fileLoadGuard() {
        val src = File("src/main/java/dev/backplane/mobile/DataViewer.kt").readText()
        val edit = src.substringAfter("private fun QuickEdit(").substringBefore("if (ext(path)")
        assertTrue(edit.contains("if (loaded != null) editing = true"))
        assertTrue(edit.contains("readOnly = loading"))
        assertTrue(edit.contains("android_files_reload, false, !busy && !loading"))
        assertTrue(edit.contains("android_files_overwrite, false, !busy && !loading"))
        val failed = edit.substringAfter("if (next == null || next.binary || next.truncated)").substringBefore("} else")
        assertTrue(failed.contains("note = Msg.android_file_bad"))
        assertFalse(failed.contains("conflict = null"))
    }
}
